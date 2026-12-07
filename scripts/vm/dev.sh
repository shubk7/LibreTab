#!/usr/bin/env bash
# Boot (or reuse) a persistent dev clone of a VM base image.
#
# Usage: dev.sh <vm> [command...]
#
# Unlike test.sh and shell.sh, the overlay survives between invocations, so an
# installed toolchain and built drivers stay put. That is what driver work
# needs. The base image is never modified.
#
# With a command, it runs the command over SSH and exits. Without one, it
# leaves the VM running and prints how to reach it.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
[ -n "$vm" ] || vm_die "usage: dev.sh <vm> [command...]"
shift

load_env
require_tools virsh virt-install qemu-img ssh scp
start_dev "$vm"
require_base
vm_start_dev

ip_file=$DEV_DIR/$vm.ip
VM_IP=$(wait_for_ip 300) || vm_die "guest never got a DHCP lease"
wait_for_ssh 900 || vm_die "sshd did not accept the harness key"
printf '%s\n' "$VM_IP" >"$ip_file"

if [ "$#" -gt 0 ]; then
    # Win32-OpenSSH's default shell is cmd.exe; PowerShell one-liners work too.
    set +e
    ssh_guest "$*"
    status=$?
    set -e
    exit "$status"
fi

cat <<EOF
dev VM $DOMAIN is running at $VM_IP

  ssh -i $SSH_KEY -o UserKnownHostsFile=/dev/null -o StrictHostKeyChecking=no $VM_USER@$VM_IP
  just vm-dev $vm '<command>'
  just vm-reset $vm          # stop it, keeping the dev disk
  just vm-reset $vm --dev    # stop it and delete the dev disk
EOF
