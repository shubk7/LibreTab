#!/usr/bin/env bash
# Install the Windows 11 base image for the VM harness.
#
# Usage: setup.sh [win11] [--force]
#
# Runs the unattended install once, waits for the guest to be provisioned, then
# shuts it down and freezes the disk as a read-only base image. Test runs boot a
# copy-on-write overlay of it, so they never modify the base. The UEFI NVRAM is
# recreated from the firmware template on every boot; provisioning installs the
# fallback boot loader that makes that work.
#
# This is the only slow step (20-40 minutes). It needs the maintainer-provided
# Windows 11 ISO path in scripts/vm/local.env; the harness never downloads one.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-win11}
force=0
shift || true
for arg in "$@"; do
    case "$arg" in
        --force) force=1 ;;
        *) vm_die "unknown argument: $arg" ;;
    esac
done

[ "$vm" = "win11" ] ||
    vm_die "only win11 is implemented so far (see docs/TESTING.md for the KDE guest)"

load_env
require_tools virt-install qemu-img virsh xorriso jq openssl python3 scp ssh
ensure_layout
ensure_ssh_key

[ -n "${LIBRETAB_WIN11_ISO:-}" ] ||
    vm_die "set LIBRETAB_WIN11_ISO in scripts/vm/local.env to your Windows 11 ISO path"
[ -f "$LIBRETAB_WIN11_ISO" ] ||
    vm_die "Windows 11 ISO not found: $LIBRETAB_WIN11_ISO"

# qemu:///system runs QEMU as the unprivileged `qemu` user, which cannot traverse
# a 0700 home directory. The maintainer's ISO usually lives under $HOME, so stage
# a copy in $ISO_DIR (ensure_layout makes it world-traversable). The copy is
# cached: it is only remade if the source size differs.
ISO=$ISO_DIR/$(basename "$LIBRETAB_WIN11_ISO")
if [ "$(readlink -f "$LIBRETAB_WIN11_ISO")" != "$(readlink -f "$ISO")" ]; then
    if [ ! -f "$ISO" ] || [ "$(stat -c %s "$LIBRETAB_WIN11_ISO")" -ne "$(stat -c %s "$ISO")" ]; then
        vm_log "staging the Windows ISO into $ISO_DIR (qemu cannot read $LIBRETAB_WIN11_ISO)"
        cp "$LIBRETAB_WIN11_ISO" "$ISO.part"
        mv "$ISO.part" "$ISO"
    fi
fi
# libvirt's security manager takes ownership of domain disks (including this
# ISO) to let the qemu user read them. Only adjust the mode while we still own
# the file; a re-run must not fail on a libvirt-owned ISO.
if [ "$(stat -c %u "$ISO")" = "$(id -u)" ]; then
    chmod 644 "$ISO"
fi

virsh_cmd list >/dev/null 2>&1 ||
    vm_die "cannot talk to $LIBVIRT_URI; install libvirt, add yourself to the libvirt group and log back in (docs/TESTING.md)"
# NetworkManager assumes virbr0 right after libvirtd creates it, so the network
# can be briefly inactive at startup. Wait a little instead of failing on the
# first sample.
network_ok=0
for _ in $(seq 1 30); do
    if virsh_cmd net-info default 2>/dev/null | grep -Eq '^Active:[[:space:]]+yes'; then
        network_ok=1
        break
    fi
    sleep 1
done
[ "$network_ok" -eq 1 ] ||
    vm_die "libvirt's default network is not active; run 'sudo virsh net-start default' and 'sudo virsh net-autostart default'"

case "$VM_DIR" in
    "$HOME"/*)
        # qemu:///system runs QEMU as the `qemu` user. A 0700 home directory
        # makes the disks unreachable and the VM will not start.
        home_mode=$(stat -c %A "$HOME")
        if [ "${home_mode:9:1}" != "x" ]; then
            vm_log "warning: $HOME is not world-executable ($home_mode), so the qemu user"
            vm_log "         may not reach $VM_DIR. Use LIBRETAB_VM_DIR=/var/lib/libvirt/images/libretab"
            vm_log "         in scripts/vm/local.env if the VM fails to start."
        fi
        ;;
esac

VDISK=$BASE_DIR/$vm-base.qcow2
BASE_META=$BASE_DIR/$vm-base.meta

if [ -e "$VDISK" ]; then
    [ "$force" -eq 1 ] ||
        vm_die "base image already exists ($VDISK); re-run with --force to replace it"
    vm_log "removing the existing base image"
    rm -f "$VDISK" "$BASE_META"
fi

start_run "$vm" setup
INSTALL_DOMAIN=$DOMAIN
# vm_stop would delete $OVERLAY, which is not what an install uses; clean up
# explicitly instead.
success=0
keep=${LIBRETAB_VM_KEEP:-0}
cleanup() {
    local status=$?
    if [ "$keep" = "1" ] && [ "$success" -ne 1 ]; then
        vm_log "LIBRETAB_VM_KEEP=1: leaving $INSTALL_DOMAIN and $VDISK in place for inspection"
        vm_log "  virsh -c $LIBVIRT_URI domdisplay $INSTALL_DOMAIN   (VNC on localhost)"
    else
        virsh_cmd destroy "$INSTALL_DOMAIN" >/dev/null 2>&1 || true
        virsh_cmd undefine "$INSTALL_DOMAIN" --nvram --tpm >/dev/null 2>&1 ||
            virsh_cmd undefine "$INSTALL_DOMAIN" --nvram >/dev/null 2>&1 ||
            virsh_cmd undefine "$INSTALL_DOMAIN" >/dev/null 2>&1 || true
        if [ "$success" -ne 1 ]; then
            rm -f "$VDISK"
        fi
    fi
    # The answer media contains the guest password and the harness public key.
    rm -rf "$BUILD_DIR/$vm-answer" "$BUILD_DIR/$vm-answer.iso"
    exit "$status"
}
trap cleanup EXIT

vm_log "building the answer ISO"
ANSWER_DIR=$BUILD_DIR/$vm-answer
rm -rf "$ANSWER_DIR"
mkdir -p "$ANSWER_DIR"
chmod 700 "$ANSWER_DIR"
python3 "$VM_SCRIPTS/render.py" \
    "$VM_SCRIPTS/$vm/autounattend.xml.tmpl" "$ANSWER_DIR/autounattend.xml" \
    VM_USER="$VM_USER" VM_HOSTNAME="$VM_HOSTNAME" \
    GUEST_PASSWORD="$(guest_password)"
chmod 600 "$ANSWER_DIR/autounattend.xml"
cp "$VM_SCRIPTS/$vm/provision.ps1" "$ANSWER_DIR/provision.ps1"
cp "$SSH_KEY.pub" "$ANSWER_DIR/authorized_keys"
ANSWER_ISO=$BUILD_DIR/$vm-answer.iso
rm -f "$ANSWER_ISO"
xorriso -as mkisofs -quiet -J -R -V LIBRETAB "$ANSWER_DIR" -o "$ANSWER_ISO"
chmod 644 "$ANSWER_ISO"
# qemu needs to read the ISO through $BUILD_DIR, but the rendered answer file
# next to it stays private.
chmod 711 "$BUILD_DIR"

vm_log "creating the 64 GB base disk (sparse)"
qemu-img create -q -f qcow2 "$VDISK" 64G

vm_log "starting the unattended Windows install (this takes 20-40 minutes)"
virt-install "${VM_COMMON_ARGS[@]}" \
    --name "$INSTALL_DOMAIN" \
    --disk path="$VDISK",format=qcow2,bus=sata \
    --disk path="$ISO",device=cdrom,bus=sata \
    --disk path="$ANSWER_ISO",device=cdrom,bus=sata \
    --boot "uefi,loader_secure=no,cdrom,hd" \
    --tpm backend.type=emulator,backend.version=2.0 \
    >"$RUN_DIR/virt-install.log" 2>&1 ||
    { vm_die "virt-install failed; see $RUN_DIR/virt-install.log"; }

# Windows UEFI media asks "Press any key to boot from CD or DVD" for a few
# seconds. There is no human in front of this VM, so answer it. Use an arrow key,
# not Enter: an arrow satisfies "any key" but cannot press Cancel if a late press
# lands on Setup's progress screen (B-025). OVMF POST can take 20+ seconds on a
# cold VM, so keep poking for a full minute.
vm_log "poking the boot prompt"
for _ in $(seq 1 30); do
    virsh_cmd send-key "$INSTALL_DOMAIN" KEY_UP >/dev/null 2>&1 || true
    sleep 2
done

# The first disk is the system disk; the other two are CD-ROMs.
DISK_TARGET=$(virsh_cmd domblklist "$INSTALL_DOMAIN" --details 2>/dev/null |
    awk '$2 == "disk" && !found { print $3; found = 1 }')

vm_log "waiting for the installed guest to appear on the network"
ip=
deadline=$((SECONDS + 3600))
boot_deadline=$((SECONDS + 900))
next_report=$((SECONDS + 60))
while [ "$SECONDS" -lt "$deadline" ]; do
    ip=$(guest_ip "$INSTALL_DOMAIN")
    [ -n "$ip" ] && break
    if ! virsh_cmd domstate "$INSTALL_DOMAIN" 2>/dev/null | grep -q running; then
        virsh_cmd screenshot "$INSTALL_DOMAIN" "$RUN_DIR/install-failure.png" >/dev/null 2>&1 || true
        vm_die "the install VM is no longer running; see $RUN_DIR"
    fi
    # Fail fast instead of waiting an hour when the guest never left the boot
    # prompt: a real install writes far more than 100 MB within a few minutes.
    if [ "$SECONDS" -ge "$boot_deadline" ]; then
        alloc=$(disk_allocation "$INSTALL_DOMAIN" "$DISK_TARGET")
        if [ -z "$alloc" ] || [ "$alloc" -lt 104857600 ]; then
            virsh_cmd screenshot "$INSTALL_DOMAIN" "$RUN_DIR/install-failure.png" >/dev/null 2>&1 || true
            vm_die "the installer never started (system disk is ${alloc:-unknown} bytes); see $RUN_DIR"
        fi
    fi
    if [ "$SECONDS" -ge "$next_report" ]; then
        vm_log "still installing ($((SECONDS / 60)) min); state: $(virsh_cmd domstate "$INSTALL_DOMAIN" 2>/dev/null || echo gone)"
        next_report=$((SECONDS + 60))
    fi
    sleep 10
done
[ -n "$ip" ] || {
    virsh_cmd screenshot "$INSTALL_DOMAIN" "$RUN_DIR/install-failure.png" >/dev/null 2>&1 || true
    vm_die "no DHCP lease after 60 minutes; see $RUN_DIR"
}
VM_IP=$ip
# During a fresh install the first lease is usually Windows PE, not the
# installed OS. wait_for_ssh refreshes the address as the guest reboots.
vm_log "first DHCP lease at $VM_IP; waiting for sshd on the installed OS"

# Installing the OpenSSH feature can spend 15+ minutes in Windows Update before
# sshd appears, on top of the OOBE reboots, so allow a full hour here.
if ! wait_for_ssh 3600; then
    virsh_cmd screenshot "$INSTALL_DOMAIN" "$RUN_DIR/sshd-failure.png" >/dev/null 2>&1 || true
    vm_die "sshd did not accept the harness key (provisioning failed?); see $RUN_DIR"
fi

vm_log "waiting for provisioning to finish"
if ! wait_for_provisioned 900; then
    ssh_guest 'type C:\provision.log' >"$RUN_DIR/provision.log" 2>&1 || true
    vm_die "guest never wrote C:\vm-provisioned.txt; see $RUN_DIR/provision.log"
fi

ssh_guest 'powershell -NoProfile -Command "Get-Content C:\vm-provisioned.txt"' \
    >"$RUN_DIR/provisioned.txt" 2>&1 || true
grep -q '^status=ok' "$RUN_DIR/provisioned.txt" || {
    cat "$RUN_DIR/provisioned.txt" >&2 || true
    vm_die "guest provisioning reported failure"
}
vm_log "guest provisioned: $(grep -E '^(caption|version|build)=' "$RUN_DIR/provisioned.txt" | tr '\n' ' ')"

vm_log "shutting the guest down"
ssh_guest 'shutdown /s /t 5 /f' >/dev/null 2>&1 || true
deadline=$((SECONDS + 300))
while [ "$SECONDS" -lt "$deadline" ]; do
    state=$(virsh_cmd domstate "$INSTALL_DOMAIN" 2>/dev/null || true)
    case "$state" in
        "" | "shut off") break ;;
    esac
    sleep 5
done
[ "$SECONDS" -lt "$deadline" ] || vm_die "guest did not shut down within 5 minutes"

# The base is now complete; the NVRAM is not part of it (see uefi fallback).
{
    echo "created=$(date -Iseconds)"
    echo "windows_iso=$(basename "$ISO")"
    echo "windows_iso_sha256=$(sha256sum "$ISO" | cut -d' ' -f1)"
    grep -E '^(caption|version|build|arch|testsigning)=' "$RUN_DIR/provisioned.txt" || true
} >"$BASE_META"
chmod a-w "$VDISK"
chmod 644 "$BASE_META"

success=1
vm_log "base image ready: $VDISK"
vm_log "run 'just vm-test win11 smoke' to boot a throwaway overlay"
