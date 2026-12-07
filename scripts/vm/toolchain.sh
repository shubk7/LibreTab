#!/usr/bin/env bash
# Install the Windows driver toolchain in a persistent dev VM.
#
# Usage: toolchain.sh <vm>
#
# Installs Visual Studio 2022 Build Tools (with the driver toolset and Spectre
# runtime libraries), the Windows 11 SDK, the matching WDK and the repo-pinned
# Rust toolchain inside `just vm-dev`'s overlay, so they survive between
# invocations and the base image stays clean. Takes 30-60 minutes on first run.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
[ -n "$vm" ] || vm_die "usage: toolchain.sh <vm>"

load_env
require_tools virsh virt-install qemu-img ssh scp
start_dev "$vm"
require_base
vm_start_dev

VM_IP=$(wait_for_ip 300) || vm_die "guest never got a DHCP lease"
wait_for_ssh 900 || vm_die "sshd did not accept the harness key"

script=$VM_SCRIPTS/$vm/toolchain.ps1
[ -f "$script" ] || vm_die "no toolchain script for $vm"
remote=$(copy_to_guest "$script") || vm_die "could not copy the toolchain script into the guest"

vm_log "installing the driver toolchain in $DOMAIN (30-60 minutes); log: $RUN_DIR/toolchain.log"
if ! run_powershell "$remote" "$RUN_DIR/toolchain.log"; then
    vm_log "the installer process failed; see $RUN_DIR/toolchain.log"
fi

if ! ssh_guest 'cmd /c "if exist C:\toolchain-done.txt (exit 0) else (exit 1)"'; then
    vm_die "toolchain install did not finish; see C:\\toolchain.log in the guest and $RUN_DIR/toolchain.log"
fi

vm_log "toolchain ready:"
ssh_guest 'cmd /c "type C:\toolchain-done.txt"'
vm_log "the $vm dev VM is still running; use 'just vm-dev $vm' for another session"
