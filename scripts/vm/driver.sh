#!/usr/bin/env bash
# Build, install and check the Windows IddCx driver in the persistent dev VM.
#
# Usage: driver.sh <vm> [build|install|check]
#
# build   copies driver/windows and the Rust workspace into the guest, then
#         compiles the driver and the SoftwareDevice host with the toolchain
#         installed by `just vm-toolchain`
# install builds, test-signs and stages the package, then creates the software
#         device through the production Rust host in an elevated scheduled task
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

# Copy sources, not host build output. Keeping C:\libretab-host\target between
# runs makes the Rust host build incremental.
vm_log "copying the Rust workspace to C:\\libretab-host"
ssh_guest 'Remove-Item C:\libretab-host\crates -Recurse -Force -ErrorAction SilentlyContinue; New-Item -ItemType Directory -Force C:\libretab-host | Out-Null'
scp -q -r "${SSH_OPTS[@]}" "$repo_root/crates" "$VM_USER@$VM_IP:C:/libretab-host/"
scp -q "${SSH_OPTS[@]}" "$repo_root/Cargo.toml" "$repo_root/Cargo.lock" \
    "$repo_root/rust-toolchain.toml" "$VM_USER@$VM_IP:C:/libretab-host/"

for script in build-driver install-driver start-device-host check-display; do
    scp -q "${SSH_OPTS[@]}" "$repo_root/scripts/windows/$script.ps1" \
        "$VM_USER@$VM_IP:C:/libretab-$script.ps1"
done

vm_log "building the driver"
ssh_guest 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\libretab-build-driver.ps1 -Project C:\libretab-driver\LibreTabIdd.vcxproj'

# Windows locks the running executable. Stop the previous host before linking,
# not just before driver installation (B-047).
ssh_guest 'Get-ScheduledTask -TaskName "LibreTabDeviceHost" -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue; Get-Process -Name "swdevice" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep -Seconds 2'

vm_log "building the Rust software-device host"
ssh_guest '$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"; Set-Location C:\libretab-host; cargo build --release -p libretab-display --example swdevice; if ($LASTEXITCODE -ne 0) { throw "Rust host build failed (exit $LASTEXITCODE)" }'

if [ "$stage" = build ]; then
    vm_log "driver built; package is C:\\libretab-driver\\x64\\Release\\LibreTabIdd"
    exit 0
fi

vm_log "installing the driver (test-signed)"
ssh_guest 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\libretab-install-driver.ps1 -Package C:\libretab-driver\x64\Release\LibreTabIdd -ReplaceExisting'

vm_log "creating the software device with the Rust host"
ssh_guest 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\libretab-start-device-host.ps1 -Executable C:\libretab-host\target\release\examples\swdevice.exe'

if [ "$stage" = install ]; then
    vm_log "driver installed; the scheduled task keeps the monitor alive"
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
