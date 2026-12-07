#!/usr/bin/env bash
# Shared helpers for the VM harness. Source this, then call load_env.
#
# Contract (docs/TESTING.md): a run starts from the read-only base image, never
# leaves a domain or overlay behind, and prints exactly one JSON object on
# stdout. Everything else goes to stderr or the run's log directory.
#
# State lives in $LIBRETAB_VM_DIR (outside the repo):
#   iso/       install media (the maintainer supplies the Windows ISO)
#   base/      read-only images and a .meta file
#   overlays/  throwaway qcow2 overlays, one per run
#   dev/       one persistent overlay per VM for interactive work (just vm-dev)
#   ssh/       the harness's ed25519 key and the generated guest password
#   logs/      one directory per run
#   build/     scratch space for the generated answer ISO

# The default is under /var/lib/libvirt because qemu:///system runs QEMU as the
# unprivileged `qemu` user, which cannot traverse a 0700 home directory.
LIBRETAB_VM_DIR=${LIBRETAB_VM_DIR:-/var/lib/libvirt/images/libretab}
LIBVIRT_URI=${LIBVIRT_URI:-qemu:///system}
VM_MEMORY_MB=${VM_MEMORY_MB:-6144}
VM_VCPUS=${VM_VCPUS:-4}
VM_USER=${LIBRETAB_VM_USER:-libretab}
VM_HOSTNAME=${LIBRETAB_VM_HOSTNAME:-libretab-vm}

vm_log() { printf '%s\n' "$*" >&2; }
vm_die() {
    printf 'error: %s\n' "$*" >&2
    exit 2
}

# Find scripts/vm/ from this file, read local.env, and set the layout paths.
load_env() {
    local here
    here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
    VM_SCRIPTS=$here
    [ -f "$here/local.env" ] ||
        vm_die "missing scripts/vm/local.env (copy local.env.example, see docs/TESTING.md)"
    # shellcheck disable=SC1091
    . "$here/local.env"
    # local.env may override it; keep the accessible default otherwise.
    VM_DIR=${LIBRETAB_VM_DIR:-/var/lib/libvirt/images/libretab}
    ISO_DIR=$VM_DIR/iso
    BASE_DIR=$VM_DIR/base
    OVERLAY_DIR=$VM_DIR/overlays
    DEV_DIR=$VM_DIR/dev
    SSH_DIR=$VM_DIR/ssh
    LOG_DIR=$VM_DIR/logs
    BUILD_DIR=$VM_DIR/build
    SSH_KEY=$SSH_DIR/id_ed25519
    export LIBVIRT_DEFAULT_URI=$LIBVIRT_URI
    vm_common_args
}

require_tools() {
    local tool
    for tool in "$@"; do
        command -v "$tool" >/dev/null ||
            vm_die "$tool is missing; follow the VM setup runbook in docs/TESTING.md"
    done
}

virsh_cmd() { virsh --connect "$LIBVIRT_URI" "$@"; }

ensure_layout() {
    mkdir -p "$VM_DIR" "$ISO_DIR" "$BASE_DIR" "$OVERLAY_DIR" "$DEV_DIR" "$SSH_DIR" "$LOG_DIR" "$BUILD_DIR"
    # qemu:///system runs QEMU as the unprivileged `qemu` user, so the image
    # directories must stay traversable. The SSH key and the rendered answer
    # files stay private.
    chmod 755 "$VM_DIR" "$ISO_DIR" "$BASE_DIR" "$OVERLAY_DIR" "$DEV_DIR" "$LOG_DIR"
    chmod 711 "$BUILD_DIR"
    chmod 700 "$SSH_DIR"
}

ensure_ssh_key() {
    if [ ! -f "$SSH_KEY" ]; then
        vm_log "generating harness SSH key in $SSH_DIR"
        ssh-keygen -q -t ed25519 -N '' -C libretab-vm-harness -f "$SSH_KEY"
    fi
    chmod 600 "$SSH_KEY"
}

# The Windows local-account password. It is only used by the unattended
# install; sshd is configured for the harness key instead.
guest_password() {
    local file=$SSH_DIR/guest-password
    if [ ! -f "$file" ]; then
        umask 077
        openssl rand -hex 16 >"$file"
    fi
    cat "$file"
}

# Set the per-run paths. Call after load_env.
start_run() {
    VM_NAME=$1
    SUITE=$2
    local stamp
    stamp=$(date +%Y%m%d-%H%M%S)
    RUN_DIR=$LOG_DIR/$VM_NAME-$SUITE-$stamp
    OVERLAY=$OVERLAY_DIR/$VM_NAME-$SUITE-$stamp.qcow2
    DOMAIN=libretab-$VM_NAME-$SUITE-$stamp
    mkdir -p "$RUN_DIR"
    : >"$RUN_DIR/known_hosts"
    VM_IP=
    vm_ssh_opts
}

# Check that the base image a suite needs exists.
require_base() {
    BASE_DISK=$BASE_DIR/$VM_NAME-base.qcow2
    [ -f "$BASE_DISK" ] ||
        vm_die "no base image $BASE_DISK; run 'just vm-setup $VM_NAME' first"
}

# Paths for a persistent dev VM (just vm-dev). Unlike a test run, the overlay
# is reused between invocations, so an installed toolchain and built drivers
# stay put. Keep the domain name stable so the VM can be found again.
start_dev() {
    VM_NAME=$1
    SUITE=dev
    RUN_DIR=$LOG_DIR/$VM_NAME-dev
    OVERLAY=$DEV_DIR/$VM_NAME.qcow2
    DOMAIN=libretab-$VM_NAME-dev
    mkdir -p "$RUN_DIR"
    : >"$RUN_DIR/known_hosts"
    VM_IP=
    vm_ssh_opts
}

# Common domain settings, filled by load_env. Disks and boot details are added
# by the caller.
vm_common_args() {
    VM_COMMON_ARGS=(
        --connect "$LIBVIRT_URI"
        # One socket with N cores, not N sockets. Windows client editions are
        # limited to a single physical socket, and libvirt's default topology
        # (sockets=N, cores=1) would leave the guest with one usable CPU (B-033).
        --memory "$VM_MEMORY_MB" --vcpus "$VM_VCPUS,sockets=1,cores=$VM_VCPUS,threads=1" \
        --cpu host-passthrough
        --machine q35
        --os-variant win11
        --network network=default,model=e1000e
        --graphics vnc,listen=127.0.0.1 --video vga
        --clock hypervclock_present=yes
        # Hyper-V enlightenments cut emulation overhead for a Windows guest.
        # virt-install 5.x wants the explicit ".state" suffix on boolean features.
        --features hyperv.relaxed.state=on,hyperv.vapic.state=on,hyperv.synic.state=on,hyperv.stimer.state=on,hyperv.tlbflush.state=on
        --noautoconsole --wait 0
        --events on_poweroff=destroy,on_reboot=restart,on_crash=destroy
    )
}

# Boot a throwaway overlay of the base image.
#
# SATA disks and an e1000e NIC on purpose: Windows has inbox drivers for both,
# so neither the install nor a test run needs the virtio-win ISO. These VMs
# check correctness, not throughput.
vm_start() {
    qemu-img create -q -f qcow2 -F qcow2 -b "$BASE_DISK" "$OVERLAY"
    virt-install "${VM_COMMON_ARGS[@]}" \
        --name "$DOMAIN" --import \
        --disk path="$OVERLAY",format=qcow2,bus=sata \
        --boot "uefi,loader_secure=no" \
        --tpm backend.type=emulator,backend.version=2.0 \
        >"$RUN_DIR/virt-install.log" 2>&1 ||
        vm_die "virt-install failed; see $RUN_DIR/virt-install.log"
}

# Boot or reuse a persistent dev overlay. The disk is created from the base only
# on first use; afterwards it is whatever the last session left behind.
vm_start_dev() {
    local state
    state=$(virsh_cmd domstate "$DOMAIN" 2>/dev/null || true)
    if [ "$state" = "running" ]; then
        vm_log "reusing running $DOMAIN"
        return 0
    fi
    if [ -n "$state" ]; then
        virsh_cmd start "$DOMAIN" >/dev/null ||
            vm_die "could not start the existing dev domain $DOMAIN"
        return 0
    fi
    if [ ! -f "$OVERLAY" ]; then
        qemu-img create -q -f qcow2 -F qcow2 -b "$BASE_DISK" "$OVERLAY"
    fi
    virt-install "${VM_COMMON_ARGS[@]}" \
        --name "$DOMAIN" --import \
        --disk path="$OVERLAY",format=qcow2,bus=sata \
        --boot "uefi,loader_secure=no" \
        --tpm backend.type=emulator,backend.version=2.0 \
        >"$RUN_DIR/virt-install.log" 2>&1 ||
        vm_die "virt-install failed; see $RUN_DIR/virt-install.log"
}

wait_for_ip() {
    local deadline=$((SECONDS + ${1:-300})) ip
    while [ "$SECONDS" -lt "$deadline" ]; do
        ip=$(guest_ip "$DOMAIN")
        if [ -n "$ip" ]; then
            echo "$ip"
            return 0
        fi
        sleep 5
    done
    return 1
}

vm_ssh_opts() {
    SSH_OPTS=(
        -i "$SSH_KEY"
        -o BatchMode=yes
        -o StrictHostKeyChecking=no
        -o "UserKnownHostsFile=$RUN_DIR/known_hosts"
        -o LogLevel=ERROR
        -o ConnectTimeout=10
        -o ServerAliveInterval=15
        -o ServerAliveCountMax=4
    )
}

ssh_guest() {
    ssh "${SSH_OPTS[@]}" "$VM_USER@$VM_IP" "$@"
}

wait_for_ssh() {
    local deadline=$((SECONDS + ${1:-600})) ip
    local next_shot=$((SECONDS + 120))
    while [ "$SECONDS" -lt "$deadline" ]; do
        # Refresh the address every pass: the first DHCP lease often belongs to
        # Windows PE during a fresh install, and the installed OS may come back
        # with a different address after its reboots.
        ip=$(guest_ip "$DOMAIN")
        if [ -n "$ip" ]; then
            VM_IP=$ip
            if ssh_guest 'exit 0' >/dev/null 2>&1; then
                return 0
            fi
        fi
        if [ "$SECONDS" -ge "$next_shot" ]; then
            virsh_cmd screenshot "$DOMAIN" "$RUN_DIR/wait-$((SECONDS / 60))min.png" >/dev/null 2>&1 || true
            vm_log "still waiting for sshd at ${VM_IP:-no lease} ($((SECONDS / 60)) min); state: $(virsh_cmd domstate "$DOMAIN" 2>/dev/null || echo gone)"
            next_shot=$((SECONDS + 120))
        fi
        sleep 5
    done
    return 1
}

# The guest's IPv4 address from libvirt's DHCP lease table (no guest agent).
# awk reads the whole stream (no early `exit`) so virsh cannot die of SIGPIPE,
# which `set -o pipefail` would turn into a fatal error.
guest_ip() {
    virsh_cmd domifaddr "$1" --source lease 2>/dev/null |
        awk '$3 == "ipv4" && !found { split($4, a, "/"); ip = a[1]; found = 1 }
             END { if (found) print ip }'
}

# Actual bytes written to a running domain's disk. Used to tell a real install
# (the disk grows as Windows PE applies the image) from a guest that is still
# sitting at the boot prompt. `domblkinfo` reports bytes by default; older
# libvirt has no `--bytes` flag. Return 0 even on failure so a transient query
# cannot abort the caller under `set -e`.
disk_allocation() {
    local dom=$1 target=$2
    virsh_cmd domblkinfo "$dom" "$target" 2>/dev/null |
        awk '/Allocation:/ && !found { print $2; found = 1 }' || true
}

wait_for_provisioned() {
    local deadline=$((SECONDS + ${1:-600}))
    while [ "$SECONDS" -lt "$deadline" ]; do
        # PowerShell does not turn a missing file into a non-zero exit status,
        # so check explicitly instead of relying on `type`.
        if ssh_guest 'powershell -NoProfile -Command "if (Test-Path C:/vm-provisioned.txt) { exit 0 } else { exit 1 }"' >/dev/null 2>&1; then
            return 0
        fi
        sleep 5
    done
    return 1
}

# Copy one file to the guest's home directory and return its Windows path.
copy_to_guest() {
    local src=$1 name
    name=$(basename "$src")
    scp -q "${SSH_OPTS[@]}" "$src" "$VM_USER@$VM_IP:$name" || return 1
    printf 'C:\\Users\\%s\\%s' "$VM_USER" "$name"
}

# Run a PowerShell file in the guest. Output goes to $2.
run_powershell() {
    local remote=$1 out=$2
    # Win32-OpenSSH's default shell is cmd.exe, so this is resolved there.
    ssh_guest "powershell -NoProfile -ExecutionPolicy Bypass -File $remote" \
        >"$out" 2>&1
}

vm_stop() {
    [ -n "${DOMAIN:-}" ] || return 0
    virsh_cmd destroy "$DOMAIN" >/dev/null 2>&1 || true
    # --tpm drops the emulated TPM state as well; older libvirt lacks the flag.
    virsh_cmd undefine "$DOMAIN" --nvram --tpm >/dev/null 2>&1 ||
        virsh_cmd undefine "$DOMAIN" --nvram >/dev/null 2>&1 ||
        virsh_cmd undefine "$DOMAIN" >/dev/null 2>&1 || true
    rm -f "$OVERLAY"
}

# Parse "CHECK<TAB>name<TAB>PASS|FAIL<TAB>message" lines into counts and a
# failures file. Tabs keep messages with spaces intact.
count_checks() {
    local out=$1 failures=$2
    local passed=0 failed=0 tag name verdict message
    : >"$failures"
    while IFS=$'\t' read -r tag name verdict message; do
        [ "$tag" = "CHECK" ] || continue
        case "$verdict" in
            PASS) passed=$((passed + 1)) ;;
            FAIL)
                failed=$((failed + 1))
                printf '%s\t%s\n' "$name" "$message" >>"$failures"
                ;;
            *)
                vm_log "ignoring malformed check line: $tag $name $verdict"
                ;;
        esac
    done <"$out"
    echo "$passed $failed"
}

# The single JSON object the contract requires. Arguments: status passed failed
# failures-file duration logs [error].
emit_result() {
    local status=$1 passed=$2 failed=$3 failures_file=$4
    shift 4
    local duration=$1 logs=${2:-} error=${3:-}
    local failures='[]'
    if [ -s "$failures_file" ]; then
        failures=$(jq -R -s \
            'split("\n") | map(select(length > 0) | split("\t") | { check: .[0], message: (.[1] // "") })' \
            "$failures_file")
    fi
    jq -n \
        --arg vm "${VM_NAME:-unknown}" --arg suite "${SUITE:-unknown}" \
        --arg image "${VM_NAME:-unknown}-base" \
        --arg status "$status" --argjson passed "$passed" --argjson failed "$failed" \
        --argjson failures "$failures" --argjson duration_s "$duration" \
        --arg logs "$logs" --arg error "$error" \
        '{ vm: $vm, suite: $suite, image: $image, status: $status,
           passed: $passed, failed: $failed, failures: $failures,
           duration_s: $duration_s, logs: $logs } +
          (if $error == "" then {} else { error: $error } end)'
}
