#!/usr/bin/env bash
# Freeze a setup VM that LIBRETAB_VM_KEEP=1 left running into a base image.
#
# Usage: freeze.sh <vm>
#
# This is the recovery path for a provisioning failure that is fixed inside the
# kept guest (for example by re-running a corrected provision.ps1 over the
# console). It verifies the readiness marker over SSH, shuts the guest down and
# marks the disk read-only, exactly like the tail of setup.sh. A normal
# `just vm-setup` does all of this itself.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
[ -n "$vm" ] || vm_die "usage: freeze.sh <vm>"

load_env
require_tools virsh ssh scp
ensure_layout

VDISK=$BASE_DIR/$vm-base.qcow2
BASE_META=$BASE_DIR/$vm-base.meta
[ -f "$VDISK" ] || vm_die "no setup disk at $VDISK; nothing to freeze"

KEPT_DOMAIN=$(virsh_cmd list --all --name 2>/dev/null | grep -m1 "^libretab-$vm-setup-" || true)
[ -n "$KEPT_DOMAIN" ] ||
    vm_die "no kept setup domain for $vm; boot it with LIBRETAB_VM_KEEP=1 just vm-setup $vm"

start_run "$vm" freeze
DOMAIN=$KEPT_DOMAIN
VM_IP=$(guest_ip "$DOMAIN") || true
[ -n "$VM_IP" ] || vm_die "the kept setup domain has no DHCP lease"
vm_log "checking $DOMAIN at $VM_IP"
wait_for_ssh 120 || vm_die "sshd does not accept the harness key; finish provisioning first"
wait_for_provisioned 60 ||
    vm_die "C:\\vm-provisioned.txt is missing; finish provisioning first"

ssh_guest 'powershell -NoProfile -Command "Get-Content C:\vm-provisioned.txt"' \
    >"$RUN_DIR/provisioned.txt" 2>&1 || true
grep -q '^status=ok' "$RUN_DIR/provisioned.txt" || {
    cat "$RUN_DIR/provisioned.txt" >&2 || true
    vm_die "guest provisioning reported failure"
}

vm_log "shutting the guest down"
ssh_guest 'shutdown /s /t 5 /f' >/dev/null 2>&1 || true
deadline=$((SECONDS + 300))
while [ "$SECONDS" -lt "$deadline" ]; do
    state=$(virsh_cmd domstate "$DOMAIN" 2>/dev/null || true)
    case "$state" in
        "" | "shut off") break ;;
    esac
    sleep 5
done
[ "$SECONDS" -lt "$deadline" ] || vm_die "guest did not shut down within 5 minutes"

{
    echo "created=$(date -Iseconds)"
    echo "windows_iso=$(basename "${LIBRETAB_WIN11_ISO:-}")"
    grep -E '^(caption|version|build|arch|testsigning)=' "$RUN_DIR/provisioned.txt" || true
} >"$BASE_META"
chmod a-w "$VDISK"
chmod 644 "$BASE_META"

virsh_cmd destroy "$DOMAIN" >/dev/null 2>&1 || true
virsh_cmd undefine "$DOMAIN" --nvram --tpm >/dev/null 2>&1 ||
    virsh_cmd undefine "$DOMAIN" --nvram >/dev/null 2>&1 ||
    virsh_cmd undefine "$DOMAIN" >/dev/null 2>&1 || true

vm_log "base image ready: $VDISK"
vm_log "run 'just vm-test $vm smoke' to boot a throwaway overlay"
