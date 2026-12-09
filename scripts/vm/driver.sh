#!/usr/bin/env bash
# Build, install and check the Windows IddCx driver in the persistent dev VM.
#
# Usage: driver.sh <vm> [build|install|check|acl|frames]
#
# build   copies driver/windows and the Rust workspace into the guest, then
#         compiles the driver and the SoftwareDevice host with the toolchain
#         installed by `just vm-toolchain`
# install builds, test-signs and stages the package, then creates the software
#         device through the production Rust host in an elevated scheduled task
# check   runs scripts/windows/check-display.ps1 in the console session and
#         fails unless the virtual display offers and accepts 2000x1200@60
# acl     proves the control interface rejects a non-elevated caller
# frames  animates the console desktop and asserts the frame ring delivers
#         frames to the Rust host (size, rate and changing content)
#
# The dev overlay keeps the toolchain between runs; the base image is never
# modified.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
stage=${2:-build}
[ -n "$vm" ] || vm_die "usage: driver.sh <vm> [build|install|check|acl|frames]"
# acl and frames only need the installed device and the built host.
case "$stage" in
    build | install | check | acl | frames) ;;
    *) vm_die "unknown stage '$stage' (expected build, install, check, acl or frames)" ;;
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

for script in build-driver install-driver start-device-host check-display animate-desktop; do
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
#
# LIBRETAB_CONTROL_MODES adds a live mode update: check-display.ps1 applies it
# through the admin-only control interface before enumerating modes, proving
# both the IOCTL path and the OS's refreshed mode list. LIBRETAB_CHECK_MODES
# and LIBRETAB_CHECK_TARGET override the expected list and the mode to apply.
check_modes=${LIBRETAB_CHECK_MODES:-2000x1200@60,1920x1080@60,1024x768@60}
check_target=${LIBRETAB_CHECK_TARGET:-2000x1200@60}
control_modes=${LIBRETAB_CONTROL_MODES:-}
for value in "$check_modes" "$check_target" "$control_modes"; do
    case "$value" in
        *[!0-9A-Za-z@.,xX]*) vm_die "display mode strings may only contain letters, digits, @, x, . and ," ;;
    esac
done

if [ -n "$control_modes" ]; then
    vm_log "live mode update: $control_modes"
fi

# Generate the scheduled-task wrapper as a file. Running it with -File avoids
# the nested quoting that -Command needs, and the mode values never become part
# of a PowerShell string assembled by the remote shell.
wrapper=$(mktemp)
trap 'rm -f "$wrapper"' EXIT
{
    printf "& 'C:\\libretab-check-display.ps1' -ExpectedModes '%s' -TargetMode '%s'" \
        "$check_modes" "$check_target"
    if [ -n "$control_modes" ]; then
        printf " -UpdateModes '%s'" "$control_modes"
    fi
    # `exit` inside a script invoked with & only ends that script; propagate its
    # status to the wrapper (and therefore to the scheduled task's result).
    printf " *> 'C:\\check-display.out'\nexit \$LASTEXITCODE\n"
} >"$wrapper"
scp -q "${SSH_OPTS[@]}" "$wrapper" "$VM_USER@$VM_IP:C:/libretab-run-check.ps1"

# Wait for an interactive scheduled task and print its final exit code.
# 267009 is "running" and 267011 is "has not run yet"; everything else is a
# result. PowerShell writes CRLF over the SSH pipe, so strip it before
# comparing.
wait_scheduled_task() {
    local name=$1
    local result=267009
    local deadline=$((SECONDS + 120))
    while [ "$SECONDS" -lt "$deadline" ]; do
        result=$(ssh_guest "if ((Get-ScheduledTask -TaskName '$name').State -eq 'Running') { 267009 } else { (Get-ScheduledTaskInfo -TaskName '$name').LastTaskResult }" | tr -d '\r\n')
        case "$result" in
            267009 | 267011) ;;
            *)
                printf '%s' "$result"
                return 0
                ;;
        esac
        sleep 2
    done
    vm_die "scheduled task $name did not finish within 2 minutes"
}

if [ "$stage" = acl ]; then
    # The control interface SDDL allows SYSTEM and Administrators only. A
    # scheduled task with -RunLevel Limited runs the same user under a filtered
    # token, the closest reproducible stand-in for an unprivileged daemon. Its
    # output goes to TEMP because a limited token cannot write to C:\ root.
    acl_wrapper=$(mktemp)
    trap 'rm -f "$acl_wrapper"' EXIT
    cat >"$acl_wrapper" <<'EOF'
$out = Join-Path $env:TEMP 'libretab-acl-check.out'
& 'C:\libretab-host\target\release\examples\swdevice.exe' --control-only --modes 1024x768@60 *> $out
exit $LASTEXITCODE
EOF
    scp -q "${SSH_OPTS[@]}" "$acl_wrapper" "$VM_USER@$VM_IP:C:/libretab-acl-check.ps1"

    vm_log "checking that the control interface rejects a limited token"
    ssh_guest 'Remove-Item (Join-Path $env:TEMP "libretab-acl-check.out") -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName "LibreTabAclCheck" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-acl-check.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Limited; Register-ScheduledTask -TaskName "LibreTabAclCheck" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabAclCheck"'

    result=$(wait_scheduled_task LibreTabAclCheck)
    output=$(ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-acl-check.out") -ErrorAction SilentlyContinue' || true)
    printf '%s\n' "$output"
    if [ "$result" = "0" ]; then
        vm_die "the control interface accepted a limited token"
    fi
    case "$output" in
        *"Access is denied"* | *"0x80070005"*) ;;
        *) vm_die "the limited-token update failed for an unexpected reason (task exit $result)" ;;
    esac
    vm_log "control interface correctly rejected the limited token"
    exit 0
fi

if [ "$stage" = frames ]; then
    # The console session animates a window so the OS keeps presenting, while
    # the capture client runs over SSH. Both only need the control interface
    # and the shared section, which the SSH session can open because it runs
    # elevated (the section DACL allows SYSTEM and Administrators).
    #
    # The stage then switches the display to another mode and captures again:
    # a new surface size makes the driver re-create the ring with a new
    # generation, so this proves delivery survives a mid-session mode change.
    vm_log "animating the desktop in the console session"
    ssh_guest 'Unregister-ScheduledTask -TaskName "LibreTabAnimate" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-animate-desktop.ps1 -Seconds 60"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Limited; Register-ScheduledTask -TaskName "LibreTabAnimate" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabAnimate"'
    sleep 3

    capture_seconds=${LIBRETAB_CAPTURE_SECONDS:-5}

    # Capture for a few seconds and fail unless frames arrived at the expected
    # size and their content changed (a static picture would not).
    capture_frames() {
        local expected=$1
        local output frames distinct geometry
        vm_log "capturing $capture_seconds s of frames at $expected"
        output=$(ssh_guest "C:\\libretab-host\\target\\release\\examples\\swdevice.exe --capture $capture_seconds")
        printf '%s\n' "$output"
        geometry=$(printf '%s\n' "$output" | sed -n 's/^ring generation=[0-9]* \([0-9]*x[0-9]*\) refresh=.*/\1/p' | head -1)
        frames=$(printf '%s\n' "$output" | sed -n 's/.*captured \([0-9]*\) frames.*/\1/p')
        distinct=$(printf '%s\n' "$output" | sed -n 's/.*with \([0-9]*\) distinct samples.*/\1/p')
        if [ "$geometry" != "$expected" ]; then
            vm_die "the frame ring reported ${geometry:-no geometry}, expected $expected"
        fi
        if [ -z "$frames" ] || [ "$frames" -lt 20 ]; then
            vm_die "the frame ring delivered too few frames (${frames:-none}); is the desktop animated?"
        fi
        if [ -z "$distinct" ] || [ "$distinct" -lt 2 ]; then
            vm_die "the captured frames never changed"
        fi
    }

    capture_frames 2000x1200

    # Apply another mode from the console session. check-display.ps1 waits for
    # the switch and verifies it, so a failure here is a display bug, not a
    # frame-transport bug.
    switch_mode() {
        local target=$1 wrapper
        wrapper=$(mktemp)
        cat >"$wrapper" <<POWERSHELL
& 'C:\\libretab-check-display.ps1' -ExpectedModes '${check_modes}' -TargetMode '$target' *> (Join-Path \$env:TEMP 'libretab-frames-mode.out')
exit \$LASTEXITCODE
POWERSHELL
        scp -q "${SSH_OPTS[@]}" "$wrapper" "$VM_USER@$VM_IP:C:/libretab-frames-mode.ps1"
        rm -f "$wrapper"
        vm_log "switching the display to $target"
        ssh_guest 'Unregister-ScheduledTask -TaskName "LibreTabFramesMode" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-frames-mode.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Highest; Register-ScheduledTask -TaskName "LibreTabFramesMode" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabFramesMode"'
        local result
        result=$(wait_scheduled_task LibreTabFramesMode)
        if [ "$result" != "0" ]; then
            ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-frames-mode.out") -ErrorAction SilentlyContinue' || true
            vm_die "switching to $target failed (task exit $result)"
        fi
        # Give the driver one presented frame to recreate the ring and publish
        # its new geometry before the capture attaches.
        sleep 2
    }

    switch_mode 1920x1080@60
    capture_frames 1920x1080

    switch_mode 2000x1200@60

    result=$(wait_scheduled_task LibreTabAnimate)
    if [ "$result" != "0" ]; then
        vm_die "the desktop animation task failed (task exit $result)"
    fi
    exit 0
fi

vm_log "checking the display in the console session"
ssh_guest 'Remove-Item C:\check-display.out -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName "LibreTabDisplayCheck" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-run-check.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Highest; Register-ScheduledTask -TaskName "LibreTabDisplayCheck" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabDisplayCheck"'

result=$(wait_scheduled_task LibreTabDisplayCheck)
ssh_guest 'Get-Content C:\check-display.out'
# A scheduled task reports the script's exit code as its last result. Any
# non-zero value is a failed check even if the output looks incomplete.
if [ "$result" != "0" ]; then
    vm_die "display check failed (task exit $result)"
fi
