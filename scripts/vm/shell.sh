#!/usr/bin/env bash
# Run one command in a throwaway clone of a VM base image.
#
# Usage: shell.sh <vm> <command...>
#
# The guest is booted fresh and destroyed afterwards unless
# LIBRETAB_VM_KEEP=1 is set, in which case the IP and log directory are printed
# so you can ssh in (the harness key is in $LIBRETAB_VM_DIR/ssh/id_ed25519).
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
[ -n "$vm" ] || vm_die "usage: shell.sh <vm> <command...>"
shift
[ "$#" -gt 0 ] || vm_die "usage: shell.sh <vm> <command...>"

load_env
require_tools virsh virt-install qemu-img ssh scp
start_run "$vm" shell
require_base

keep=${LIBRETAB_VM_KEEP:-0}
status=0
cleanup() {
    local rc=$?
    if [ "$keep" = "1" ]; then
        vm_log "LIBRETAB_VM_KEEP=1: leaving $DOMAIN running at ${VM_IP:-unknown}; logs in $RUN_DIR"
    else
        vm_stop
    fi
    exit "$rc"
}
trap cleanup EXIT

vm_start
VM_IP=$(wait_for_ip 300) || vm_die "guest never got a DHCP lease"
wait_for_ssh 900 || vm_die "sshd did not accept the harness key"

# Win32-OpenSSH's default shell is cmd.exe; PowerShell one-liners work too.
set +e
ssh_guest "$*"
status=$?
set -e
exit "$status"
