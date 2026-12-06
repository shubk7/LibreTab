#!/usr/bin/env bash
# Run a test suite in a clean clone of a VM base image.
#
# Usage: test.sh <vm> <suite>
#
# Contract (docs/TESTING.md): boot a throwaway overlay, run the suite, collect
# logs, destroy the domain and overlay, print exactly one JSON object on stdout.
#
# Set LIBRETAB_VM_KEEP=1 to leave the domain running after the run (debugging);
# the JSON then names the IP and the run directory.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
suite=${2:-}
[ -n "$vm" ] && [ -n "$suite" ] || vm_die "usage: test.sh <vm> <suite>"

load_env
require_tools virsh virt-install qemu-img ssh scp jq
start_run "$vm" "$suite"
require_base

suite_ps1=$VM_SCRIPTS/suites/$vm/$suite.ps1
suite_sh=$VM_SCRIPTS/suites/$vm/$suite.sh
[ -f "$suite_ps1" ] || [ -f "$suite_sh" ] ||
    vm_die "no suite '$suite' for $vm (looked in $VM_SCRIPTS/suites/$vm/)"

keep=${LIBRETAB_VM_KEEP:-0}
started=$SECONDS
cleanup() {
    local status=$?
    if [ "$keep" = "1" ]; then
        vm_log "LIBRETAB_VM_KEEP=1: leaving $DOMAIN running at ${VM_IP:-unknown}; logs in $RUN_DIR"
    else
        vm_stop
    fi
    exit "$status"
}
trap cleanup EXIT

harness_error() {
    local message=$1
    vm_log "harness error: $message"
    emit_result error 0 0 /dev/null "$((SECONDS - started))" "$RUN_DIR" "$message"
    exit 1
}

vm_log "booting a fresh overlay of $vm"
vm_start
VM_IP=$(wait_for_ip 300) || harness_error "guest never got a DHCP lease"
vm_log "guest at $VM_IP"
wait_for_ssh 900 || harness_error "sshd did not accept the harness key"

vm_log "collecting guest diagnostics"
{
    echo "== bcdedit =="
    ssh_guest 'cmd /c "bcdedit /enum {current}"' 2>&1 || true
    echo
    echo "== pnputil /enum-drivers =="
    ssh_guest 'pnputil /enum-drivers' 2>&1 || true
    echo
    echo "== display devices =="
    ssh_guest 'powershell -NoProfile -Command "Get-PnpDevice -Class Display | Format-List Status,Class,FriendlyName,InstanceId"' 2>&1 || true
    echo
    echo "== video controllers =="
    ssh_guest 'powershell -NoProfile -Command "Get-CimInstance Win32_VideoController | Format-List Name,DriverVersion,Status"' 2>&1 || true
} >"$RUN_DIR/guest-info.txt" 2>&1
scp -q "${SSH_OPTS[@]}" "$VM_USER@$VM_IP:C:/provision.log" "$RUN_DIR/provision.log" 2>/dev/null || true

vm_log "running suite '$suite'"
if [ -f "$suite_ps1" ]; then
    remote=$(copy_to_guest "$suite_ps1") || harness_error "could not copy the suite into the guest"
    run_powershell "$remote" "$RUN_DIR/suite.log" || true
else
    remote=$(copy_to_guest "$suite_sh") || harness_error "could not copy the suite into the guest"
    ssh_guest "bash ~/$suite.sh" >"$RUN_DIR/suite.log" 2>&1 || true
fi

read -r passed failed < <(count_checks "$RUN_DIR/suite.log" "$RUN_DIR/failures.tsv")
if [ "$passed" -eq 0 ] && [ "$failed" -eq 0 ]; then
    harness_error "suite produced no CHECK lines; see $RUN_DIR/suite.log"
fi

status=fail
[ "$failed" -eq 0 ] && status=pass
vm_log "$suite: $passed passed, $failed failed ($((SECONDS - started))s)"

emit_result "$status" "$passed" "$failed" "$RUN_DIR/failures.tsv" \
    "$((SECONDS - started))" "$RUN_DIR"
