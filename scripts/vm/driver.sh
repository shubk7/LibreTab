#!/usr/bin/env bash
# Build, install and check the Windows IddCx driver in the persistent dev VM.
#
# Usage: driver.sh <vm> [build|install|check]
#
# build   copies driver/windows into the guest and compiles it with the WDK
#         toolset installed by `just vm-toolchain`
# install builds, test-signs, stages the package and binds it to a
#         root-enumerated test device (devgen); the daemon's SwDeviceCreate
#         path is not part of this yet
# check   runs scripts/windows/check-display.ps1 in the console session and
#         fails unless the virtual display offers and accepts 2000x1200@60
#
# The dev overlay keeps the toolchain between runs; the base image is never
# modified.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
stage=${2:-build}
[ -n "$vm" ] || vm_die "usage: driver.sh <vm> [build|install|check]"
case "$stage" in
    build | install | check) ;;
    *) vm_die "unknown stage '$stage' (expected build, install or check)" ;;
esac

load_env
require_tools virsh virt-install qemu-img ssh scp
start_dev "$vm"
require_base
vm_start_dev

VM_IP=$(wait_for_ip 300) || vm_die "guest never got a DHCP lease"
wait_for_ssh 900 || vm_die "sshd did not accept the harness key"

repo_root=$(cd "$here/../.." && pwd)
src=$repo_root/driver/windows

vm_log "copying $src to C:\\libretab-driver"
ssh_guest 'Remove-Item C:\libretab-driver -Recurse -Force -ErrorAction SilentlyContinue' >/dev/null 2>&1 || true
scp -q -r "${SSH_OPTS[@]}" "$src" "$VM_USER@$VM_IP:C:/libretab-driver"

for script in build-driver install-driver check-display; do
    scp -q "${SSH_OPTS[@]}" "$repo_root/scripts/windows/$script.ps1" \
        "$VM_USER@$VM_IP:C:/libretab-$script.ps1"
done

vm_log "building the driver"
ssh_guest 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\libretab-build-driver.ps1 -Project C:\libretab-driver\LibreTabIdd.vcxproj'

if [ "$stage" = build ]; then
    vm_log "driver built; package is C:\\libretab-driver\\x64\\Release\\LibreTabIdd"
    exit 0
fi

vm_log "installing the driver (test-signed)"
ssh_guest 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\libretab-install-driver.ps1 -Package C:\libretab-driver\x64\Release\LibreTabIdd -CreateTestDevice -ReplaceExisting'

if [ "$stage" = install ]; then
    vm_log "driver installed"
    exit 0
fi

# The display probe needs the console session: SSH runs in session 0, where
# there are no displays. The VM autologons (see docs/TESTING.md), so run the
# script from an interactive scheduled task and read its output file.
vm_log "checking the display in the console session"
ssh_guest 'Remove-Item C:\check-display.out -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName "LibreTabDisplayCheck" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -Command `"& ''C:\libretab-check-display.ps1'' *> ''C:\check-display.out''`""; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Highest; Register-ScheduledTask -TaskName "LibreTabDisplayCheck" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabDisplayCheck"'

deadline=$((SECONDS + 90))
while [ "$SECONDS" -lt "$deadline" ]; do
    if ssh_guest 'cmd /c "if exist C:\check-display.out (exit 0) else (exit 1)"' >/dev/null 2>&1; then
        break
    fi
    sleep 3
done
if ! ssh_guest 'cmd /c "if exist C:\check-display.out (exit 0) else (exit 1)"' >/dev/null 2>&1; then
    vm_die "display check produced no output; is the console session logged in (autologon) and the driver installed?"
fi

# Give the script time to finish writing after the file appears.
sleep 5
ssh_guest 'Get-Content C:\check-display.out'
