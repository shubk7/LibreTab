#!/usr/bin/env bash
# Build, install and check the Windows IddCx driver in the persistent dev VM.
#
# Usage: driver.sh <vm> [build|install|check|acl|frames|helper|ipc|gui|dist|installer]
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
# helper  runs the privileged display helper elevated and an unprivileged
#         client through it; asserts frames arrive and survive a mode change,
#         then checks `libretab doctor` reports the helper and ring as healthy
# ipc     starts libretabd in the console session and checks the Windows
#         named-pipe IPC from a second session (status, duplicate bind, shutdown)
# gui     builds the Slint dashboard, starts it in the console session against
#         libretabd and fails unless it creates its window and stays alive
# dist    builds the Windows release bundle and checks its contents
# installer builds the bundle, runs its install.ps1 elevated, verifies the
#         installed helper/device/doctor, then runs uninstall.ps1 and verifies
#         the removal
#
# The dev overlay keeps the toolchain between runs; the base image is never
# modified.
set -euo pipefail

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck source=lib.sh
. "$here/lib.sh"

vm=${1:-}
stage=${2:-build}
[ -n "$vm" ] || vm_die "usage: driver.sh <vm> [build|install|check|acl|frames|helper|ipc|gui|dist|installer]"
# acl, frames and helper only need the installed device and the built host.
case "$stage" in
    build | install | check | acl | frames | helper | ipc | gui | dist | installer) ;;
    *) vm_die "unknown stage '$stage' (expected build, install, check, acl, frames, helper, ipc, gui, dist or installer)" ;;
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
# The Windows bundle script reads packaging/windows and LICENSE.
ssh_guest 'New-Item -ItemType Directory -Force C:\libretab-host\scripts | Out-Null'
scp -q -r "${SSH_OPTS[@]}" "$repo_root/packaging" "$VM_USER@$VM_IP:C:/libretab-host/"
scp -q -r "${SSH_OPTS[@]}" "$repo_root/scripts/windows" "$VM_USER@$VM_IP:C:/libretab-host/scripts/"
scp -q "${SSH_OPTS[@]}" "$repo_root/LICENSE" "$VM_USER@$VM_IP:C:/libretab-host/"

for script in build-driver install-driver start-device-host check-display animate-desktop; do
    scp -q "${SSH_OPTS[@]}" "$repo_root/scripts/windows/$script.ps1" \
        "$VM_USER@$VM_IP:C:/libretab-$script.ps1"
done

vm_log "building the driver"
ssh_guest 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\libretab-build-driver.ps1 -Project C:\libretab-driver\LibreTabIdd.vcxproj'

# Windows locks the running executable. Stop the previous host before linking,
# not just before driver installation (B-047).
ssh_guest 'Get-ScheduledTask -TaskName "LibreTabDeviceHost" -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue; Get-ScheduledTask -TaskName "LibreTabDisplayHost" -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue; Get-Process -Name "swdevice" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Get-Process -Name "libretab-display-host" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep -Seconds 2'

vm_log "building the Rust software-device host"
ssh_guest '$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"; Set-Location C:\libretab-host; cargo build --release -p libretab-display --example swdevice --example display_client; if ($LASTEXITCODE -ne 0) { throw "Rust host build failed (exit $LASTEXITCODE)" }; cargo build --release -p libretab-display-host -p libretab-cli --no-default-features; if ($LASTEXITCODE -ne 0) { throw "Display helper/CLI build failed (exit $LASTEXITCODE)" }'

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

if [ "$stage" = helper ]; then
    # Run the privileged helper elevated and the capture client with a limited
    # token, in the same console session. The client never opens the control
    # interface or the admin-only section: it only talks to the helper's pipe
    # and maps the handles duplicated into its process (ADR-0034).
    helper_modes=${LIBRETAB_HELPER_MODES:-2000x1200@60,1920x1080@60,1024x768@60}
    capture_seconds=${LIBRETAB_CAPTURE_SECONDS:-5}
    case "$helper_modes" in
        *[!0-9A-Za-z@.,xX]*) vm_die "display mode strings may only contain letters, digits, @, x, . and ," ;;
    esac

    vm_log "stopping the direct device host so the helper can own the display"
    ssh_guest 'Get-ScheduledTask -TaskName "LibreTabDeviceHost" -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue; Get-Process -Name "swdevice" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep -Seconds 3; exit 0'

    helper_wrapper=$(mktemp)
    client_wrapper=$(mktemp)
    client_start_wrapper=$(mktemp)
    trap 'rm -f "$helper_wrapper" "$client_wrapper" "$client_start_wrapper"' EXIT
    cat >"$helper_wrapper" <<POWERSHELL
\$out = 'C:\\libretab-helper.log'
Remove-Item \$out -ErrorAction SilentlyContinue
& 'C:\\libretab-host\\target\\release\\libretab-display-host.exe' --modes '${helper_modes}' *> \$out
exit \$LASTEXITCODE
POWERSHELL
    cat >"$client_wrapper" <<POWERSHELL
param([int]\$Seconds = ${capture_seconds})
\$out = Join-Path \$env:TEMP 'libretab-helper-client.out'
Remove-Item \$out -ErrorAction SilentlyContinue
& 'C:\\libretab-host\\target\\release\\examples\\display_client.exe' --seconds \$Seconds --modes '${helper_modes}' *> \$out
exit \$LASTEXITCODE
POWERSHELL
    cat >"$client_start_wrapper" <<'POWERSHELL'
param([int]$Seconds = 5)
Remove-Item (Join-Path $env:TEMP 'libretab-helper-client.out') -ErrorAction SilentlyContinue
Unregister-ScheduledTask -TaskName 'LibreTabDisplayClient' -Confirm:$false -ErrorAction SilentlyContinue
$a = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-helper-client.ps1 -Seconds $Seconds"
$p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Limited
Register-ScheduledTask -TaskName 'LibreTabDisplayClient' -Action $a -Principal $p -Force | Out-Null
Start-ScheduledTask -TaskName 'LibreTabDisplayClient'
POWERSHELL
    scp -q "${SSH_OPTS[@]}" "$helper_wrapper" "$VM_USER@$VM_IP:C:/libretab-helper-run.ps1"
    scp -q "${SSH_OPTS[@]}" "$client_wrapper" "$VM_USER@$VM_IP:C:/libretab-helper-client.ps1"
    scp -q "${SSH_OPTS[@]}" "$client_start_wrapper" "$VM_USER@$VM_IP:C:/libretab-helper-client-start.ps1"

    vm_log "starting the privileged display helper"
    ssh_guest 'Unregister-ScheduledTask -TaskName "LibreTabDisplayHost" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-helper-run.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Highest; Register-ScheduledTask -TaskName "LibreTabDisplayHost" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabDisplayHost"'
    helper_ready=0
    for _ in $(seq 1 15); do
        if ssh_guest 'if (Get-Process -Name "libretab-display-host" -ErrorAction SilentlyContinue) { exit 0 } else { exit 1 }'; then
            helper_ready=1
            break
        fi
        sleep 2
    done
    if [ "$helper_ready" -ne 1 ]; then
        ssh_guest 'Get-ScheduledTask -TaskName "LibreTabDisplayHost" | Format-List State; Get-ScheduledTaskInfo -TaskName "LibreTabDisplayHost" | Format-List LastTaskResult,LastRunTime; Get-Content C:\libretab-helper.log -ErrorAction SilentlyContinue' || true
        vm_die "the display helper did not start"
    fi
    # Device creation can finish after the process appears; give the pipe a
    # moment before the first client (which retries its own connect).
    sleep 4

    switch_helper_mode() {
        local target=$1 wrapper result
        wrapper=$(mktemp)
        cat >"$wrapper" <<POWERSHELL
& 'C:\\libretab-check-display.ps1' -ExpectedModes '${helper_modes}' -TargetMode '${target}' *> (Join-Path \$env:TEMP 'libretab-helper-mode.out')
exit \$LASTEXITCODE
POWERSHELL
        scp -q "${SSH_OPTS[@]}" "$wrapper" "$VM_USER@$VM_IP:C:/libretab-helper-mode.ps1"
        rm -f "$wrapper"
        vm_log "switching the display to $target"
        ssh_guest 'Unregister-ScheduledTask -TaskName "LibreTabHelperMode" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-helper-mode.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Highest; Register-ScheduledTask -TaskName "LibreTabHelperMode" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabHelperMode"'
        result=$(wait_scheduled_task LibreTabHelperMode)
        if [ "$result" != "0" ]; then
            ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-helper-mode.out") -ErrorAction SilentlyContinue' || true
            vm_die "switching to $target failed (task exit $result)"
        fi
        sleep 2
    }

    # Windows remembers the monitor's last mode. Pin the baseline so the test
    # does not depend on state left by a previous run, and so the animation
    # window lands on the virtual display.
    switch_helper_mode 2000x1200@60

    vm_log "animating the desktop on the virtual display"
    ssh_guest 'Unregister-ScheduledTask -TaskName "LibreTabAnimate" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-animate-desktop.ps1 -Seconds 90"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Limited; Register-ScheduledTask -TaskName "LibreTabAnimate" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabAnimate"'
    sleep 3

    # Start a client run without waiting; `check_helper_output` waits for it.
    start_helper_client() {
        local seconds=$1
        ssh_guest "powershell -NoProfile -ExecutionPolicy Bypass -File C:\\libretab-helper-client-start.ps1 -Seconds ${seconds}"
    }

    helper_output=
    check_helper_output() {
        local expected=$1
        local result geometry frames distinct
        result=$(wait_scheduled_task LibreTabDisplayClient)
        helper_output=$(ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-helper-client.out") -ErrorAction SilentlyContinue' || true)
        printf '%s\n' "$helper_output"
        if [ "$result" != "0" ]; then
            vm_die "the unprivileged client failed through the helper (task exit $result)"
        fi
        geometry=$(printf '%s\n' "$helper_output" | sed -n 's/.*geometry=\([0-9]*x[0-9]*\)@.*/\1/p' | head -1)
        frames=$(printf '%s\n' "$helper_output" | sed -n 's/.*captured \([0-9]*\) frames.*/\1/p' | head -1)
        distinct=$(printf '%s\n' "$helper_output" | sed -n 's/.*with \([0-9]*\) distinct samples.*/\1/p' | head -1)
        if [ "$geometry" != "$expected" ]; then
            vm_die "the helper client reported ${geometry:-no geometry}, expected $expected"
        fi
        if [ -z "$frames" ] || [ "$frames" -lt 20 ]; then
            vm_die "the helper delivered too few frames (${frames:-none}); is the desktop animated?"
        fi
        if [ -z "$distinct" ] || [ "$distinct" -lt 2 ]; then
            vm_die "the frames captured through the helper never changed"
        fi
    }

    capture_through_helper() {
        local expected=$1
        vm_log "capturing $capture_seconds s through the helper at $expected"
        start_helper_client "$capture_seconds"
        check_helper_output "$expected"
    }

    # Keep one client running across a live mode change: the driver creates a
    # new ring generation, so the same process must re-attach through the
    # helper (which re-duplicates the new handles) and keep delivering frames.
    capture_across_mode_change() {
        local target=$1
        local expected=$2
        vm_log "capturing through the helper while switching to $target"
        start_helper_client 25
        sleep 4
        switch_helper_mode "$target"
        check_helper_output "$expected"
        case "$helper_output" in
            *2000x1200*) ;;
            *) vm_die "the client never captured at 2000x1200 before the switch" ;;
        esac
        case "$helper_output" in
            *"$expected"*) ;;
            *) vm_die "the client never re-attached at $expected" ;;
        esac
    }

    capture_through_helper 2000x1200
    capture_across_mode_change 1920x1080@60 1920x1080
    switch_helper_mode 2000x1200@60

    # Doctor is the check users run before streaming. On Windows it probes the
    # helper pipe and the frame ring, which proves the daemon's path end to end.
    vm_log "checking libretab doctor against the running helper"
    doctor_output=$(ssh_guest '& "C:\libretab-host\target\release\libretab.exe" doctor 2>&1; exit $LASTEXITCODE' 2>&1) || true
    printf '%s\n' "$doctor_output"
    case "$doctor_output" in
        *"ok   display helper"*"2000x1200"*) ;;
        *) vm_die "libretab doctor did not report the helper and its 2000x1200 ring as healthy" ;;
    esac

    ssh_guest 'Get-ScheduledTask -TaskName "LibreTabAnimate" -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue; Get-ScheduledTask -TaskName "LibreTabDisplayHost" -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue; Get-Process -Name "libretab-display-host" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; exit 0'
    vm_log "the privileged helper path delivered frames and survived a mode change"
    exit 0
fi

# Start libretabd with the fake backend from a limited console-session task.
# The log and data directory live under the user's TEMP because a limited
# token cannot write to the root of C:. `$1` is a local temp file used to ship
# the wrapper script to the guest.
start_fake_daemon() {
    local wrapper=$1
    cat >"$wrapper" <<'POWERSHELL'
$out = Join-Path $env:TEMP 'libretab-daemon.log'
Remove-Item $out -ErrorAction SilentlyContinue
$env:LIBRETAB_DATA_DIR = Join-Path $env:TEMP 'libretab-daemon-data'
& 'C:\libretab-host\target\release\libretabd.exe' --display fake *> $out
exit $LASTEXITCODE
POWERSHELL
    scp -q "${SSH_OPTS[@]}" "$wrapper" "$VM_USER@$VM_IP:C:/libretab-daemon-run.ps1"
    ssh_guest 'Get-ScheduledTask -TaskName "LibreTabDaemon" -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue; Get-Process -Name "libretabd" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Remove-Item (Join-Path $env:TEMP "libretab-daemon-data") -Recurse -Force -ErrorAction SilentlyContinue; Start-Sleep -Seconds 1; Unregister-ScheduledTask -TaskName "LibreTabDaemon" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-daemon-run.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Limited; Register-ScheduledTask -TaskName "LibreTabDaemon" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabDaemon"'
}

# Stop a daemon left by an earlier run. Cargo cannot replace a running .exe on
# Windows, so this also runs before a build.
stop_daemon() {
    ssh_guest 'Get-ScheduledTask -TaskName "LibreTabDaemon" -ErrorAction SilentlyContinue | Stop-ScheduledTask -ErrorAction SilentlyContinue; Get-Process -Name "libretabd" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName "LibreTabDaemon" -Confirm:$false -ErrorAction SilentlyContinue; exit 0'
}

# Poll `libretab status` until the named pipe answers, printing the status.
wait_daemon_ready() {
    local out
    for _ in $(seq 1 30); do
        if out=$(ssh_guest '& "C:\libretab-host\target\release\libretab.exe" status 2>&1; exit $LASTEXITCODE' 2>&1); then
            printf '%s\n' "$out"
            return 0
        fi
        sleep 1
    done
    return 1
}

if [ "$stage" = ipc ]; then
    # The Windows daemon IPC is a same-user named pipe. Run libretabd in the
    # console session and talk to it from this SSH session (session 0): the
    # pipe DACL must admit the same user across sessions, and a second daemon
    # must fail instead of competing for the name.
    vm_log "building libretabd and libretab for the IPC check"
    stop_daemon
    ssh_guest '$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"; Set-Location C:\libretab-host; cargo build --release -p libretab-daemon -p libretab-cli --no-default-features; if ($LASTEXITCODE -ne 0) { throw "daemon/CLI build failed (exit $LASTEXITCODE)" }'

    daemon_wrapper=$(mktemp)
    trap 'rm -f "$daemon_wrapper"' EXIT
    vm_log "starting libretabd in the console session"
    start_fake_daemon "$daemon_wrapper"

    if ! status_output=$(wait_daemon_ready); then
        ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-daemon.log") -ErrorAction SilentlyContinue' || true
        vm_die "the CLI could not reach libretabd over the named pipe"
    fi
    printf '%s\n' "$status_output"
    case "$status_output" in
        *"Display:  fake"*) ;;
        *) vm_die "libretab status did not report the fake backend" ;;
    esac

    vm_log "checking that a second daemon cannot bind the pipe"
    second_output=$(ssh_guest '& "C:\libretab-host\target\release\libretabd.exe" --display fake 2>&1; exit $LASTEXITCODE' 2>&1 || true)
    printf '%s\n' "$second_output"
    case "$second_output" in
        *"already running"*) ;;
        *) vm_die "a second libretabd was not rejected on the existing pipe" ;;
    esac

    vm_log "shutting libretabd down through the pipe"
    ssh_guest '& "C:\libretab-host\target\release\libretab.exe" shutdown'
    result=$(wait_scheduled_task LibreTabDaemon)
    if [ "$result" != "0" ]; then
        ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-daemon.log") -ErrorAction SilentlyContinue' || true
        vm_die "libretabd did not exit cleanly after shutdown (task exit $result)"
    fi
    ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-daemon.log") -ErrorAction SilentlyContinue' || true
    vm_log "the named-pipe IPC round-trip, duplicate-bind and shutdown checks passed"
    exit 0
fi

if [ "$stage" = gui ]; then
    # The dashboard is a Slint window. Start it from a limited console-session
    # task (the SSH session has no desktop) against a running daemon, and fail
    # unless Slint creates its window and keeps the process alive.
    vm_log "building libretabd, libretab and the dashboard for the GUI check"
    stop_daemon
    ssh_guest '$env:Path = "$env:USERPROFILE\.cargo\bin;$env:Path"; Set-Location C:\libretab-host; cargo build --release -p libretab-daemon -p libretab-cli -p libretab-gui --no-default-features; if ($LASTEXITCODE -ne 0) { throw "daemon/CLI/GUI build failed (exit $LASTEXITCODE)" }'

    daemon_wrapper=$(mktemp)
    gui_wrapper=$(mktemp)
    trap 'rm -f "$daemon_wrapper" "$gui_wrapper"' EXIT
    vm_log "starting libretabd in the console session"
    start_fake_daemon "$daemon_wrapper"
    if ! wait_daemon_ready >/dev/null; then
        ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-daemon.log") -ErrorAction SilentlyContinue' || true
        vm_die "the CLI could not reach libretabd over the named pipe"
    fi

    cat >"$gui_wrapper" <<'POWERSHELL'
$exe = 'C:\libretab-host\target\release\libretab-gui.exe'
$out = Join-Path $env:TEMP 'libretab-gui-check.out'
Remove-Item $out -ErrorAction SilentlyContinue

# Start the dashboard, wait until it has a window (window mode) or has run
# long enough for the tray to be created (tray mode), then stop it.
function Probe([string]$mode, [string[]]$arguments, [int]$ticks, [bool]$wantTitle) {
    $log = Join-Path $env:TEMP "libretab-gui-$mode.log"
    Remove-Item $log -ErrorAction SilentlyContinue
    $params = @{
        FilePath = $exe
        RedirectStandardError = $log
        PassThru = $true
    }
    if ($arguments.Count -gt 0) { $params.ArgumentList = $arguments }
    $proc = Start-Process @params
    $title = ''
    for ($i = 0; $i -lt $ticks; $i++) {
        Start-Sleep -Milliseconds 500
        $proc.Refresh()
        if ($proc.HasExited) { break }
        $title = $proc.MainWindowTitle
        if ($wantTitle -and $title) { break }
    }
    $exited = $proc.HasExited
    if (-not $exited) { Stop-Process -Id $proc.Id -Force }
    $err = ''
    if (Test-Path $log) { $err = Get-Content $log -Raw }
    $trayUnavailable = [bool]($err -match 'system tray unavailable')
    return "mode=$mode pid=$($proc.Id) title=$title exited=$exited trayUnavailable=$trayUnavailable"
}

$window = Probe 'window' @() 30 $true
$tray = Probe 'tray' @('--tray') 10 $false
$window, $tray | Set-Content $out
if ($window -like '*title=LibreTab*exited=False*' -and
    $tray -like '*exited=False*trayUnavailable=False*') {
    exit 0
} else {
    exit 1
}
POWERSHELL
    scp -q "${SSH_OPTS[@]}" "$gui_wrapper" "$VM_USER@$VM_IP:C:/libretab-gui-run.ps1"

    vm_log "starting the dashboard in the console session"
    ssh_guest 'Unregister-ScheduledTask -TaskName "LibreTabGui" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-gui-run.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Limited; Register-ScheduledTask -TaskName "LibreTabGui" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabGui"'
    result=$(wait_scheduled_task LibreTabGui)
    gui_output=$(ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-gui-check.out") -ErrorAction SilentlyContinue' 2>&1 || true)
    printf '%s\n' "$gui_output"
    if [ "$result" != "0" ]; then
        ssh_guest 'Get-ScheduledTask -TaskName "LibreTabGui" | Format-List State; Get-ScheduledTaskInfo -TaskName "LibreTabGui" | Format-List LastTaskResult; Get-Content (Join-Path $env:TEMP "libretab-gui-window.log") -ErrorAction SilentlyContinue; Get-Content (Join-Path $env:TEMP "libretab-gui-tray.log") -ErrorAction SilentlyContinue' || true
        vm_die "the dashboard did not show its window (task exit $result)"
    fi
    case "$gui_output" in
        *"mode=window"*"title=LibreTab"*"exited=False"*) ;;
        *) vm_die "the dashboard window title was not reported as LibreTab" ;;
    esac
    case "$gui_output" in
        *"mode=tray"*"exited=False"*"trayUnavailable=False"*) ;;
        *) vm_die "the dashboard did not create a tray icon" ;;
    esac

    vm_log "shutting libretabd down through the pipe"
    ssh_guest '& "C:\libretab-host\target\release\libretab.exe" shutdown'
    result=$(wait_scheduled_task LibreTabDaemon)
    if [ "$result" != "0" ]; then
        ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-daemon.log") -ErrorAction SilentlyContinue' || true
        vm_die "libretabd did not exit cleanly after shutdown (task exit $result)"
    fi
    vm_log "the dashboard built, connected, rendered its window and created its tray icon over the Windows IPC"
    exit 0
fi

if [ "$stage" = installer ]; then
    # Build the same bundle `dist` verifies, then exercise what users run:
    # install.ps1 from an elevated task, the installed helper/device/doctor, and
    # uninstall.ps1. The install uses the default Program Files path.
    vm_log "building the Windows release bundle for the installer check"
    ssh_guest 'Remove-Item C:\libretab-dist, C:\libretab-bundle -Recurse -Force -ErrorAction SilentlyContinue; exit 0'
    ssh_guest 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\libretab-host\scripts\windows\dist.ps1 -SkipDriverBuild -NoFfmpeg -DriverProject C:\libretab-driver\LibreTabIdd.vcxproj -OutDir C:\libretab-dist' || vm_die "dist.ps1 failed"
    ssh_guest 'powershell -NoProfile -Command "Expand-Archive -LiteralPath (Get-ChildItem C:\libretab-dist -Filter *.zip | Select-Object -First 1 -ExpandProperty FullName) -DestinationPath C:\libretab-bundle -Force"' || vm_die "could not extract the bundle"

    install_wrapper=$(mktemp)
    uninstall_wrapper=$(mktemp)
    trap 'rm -f "$install_wrapper" "$uninstall_wrapper"' EXIT
    cat >"$install_wrapper" <<'POWERSHELL'
$root = (Get-ChildItem C:\libretab-bundle -Directory | Select-Object -First 1).FullName
$out = Join-Path $env:TEMP 'libretab-install.out'
Remove-Item $out -ErrorAction SilentlyContinue
try {
    & (Join-Path $root 'install.ps1') -TrustTestCertificate *> $out
} catch {
    $_ | Out-String | Add-Content $out
    exit 1
}
exit 0
POWERSHELL
    cat >"$uninstall_wrapper" <<'POWERSHELL'
$root = (Get-ChildItem C:\libretab-bundle -Directory | Select-Object -First 1).FullName
$out = Join-Path $env:TEMP 'libretab-uninstall.out'
Remove-Item $out -ErrorAction SilentlyContinue
try {
    & (Join-Path $root 'uninstall.ps1') *> $out
} catch {
    $_ | Out-String | Add-Content $out
    exit 1
}
exit 0
POWERSHELL
    scp -q "${SSH_OPTS[@]}" "$install_wrapper" "$VM_USER@$VM_IP:C:/libretab-install-run.ps1"
    scp -q "${SSH_OPTS[@]}" "$uninstall_wrapper" "$VM_USER@$VM_IP:C:/libretab-uninstall-run.ps1"

    vm_log "running the bundle's install.ps1 from an elevated task"
    ssh_guest 'Unregister-ScheduledTask -TaskName "LibreTabInstaller" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-install-run.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Highest; Register-ScheduledTask -TaskName "LibreTabInstaller" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabInstaller"'
    result=$(wait_scheduled_task LibreTabInstaller)
    ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-install.out") -ErrorAction SilentlyContinue' || true
    if [ "$result" != "0" ]; then
        vm_die "the bundle's install.ps1 failed (task exit $result)"
    fi

    if ! ssh_guest 'foreach ($name in @("libretabd.exe", "libretab.exe", "libretab-gui.exe", "libretab-display-host.exe")) { if (-not (Test-Path (Join-Path "C:\Program Files\LibreTab" $name))) { Write-Host "missing $name"; exit 1 } }; exit 0'; then
        vm_die "install.ps1 did not copy every binary into Program Files"
    fi

    # The helper creates the software device, so require both before probing.
    installed=0
    for _ in $(seq 1 30); do
        if ssh_guest 'if ((Get-Process -Name "libretab-display-host" -ErrorAction SilentlyContinue) -and (Get-PnpDevice -InstanceId "SWD\LibreTab\LibreTabIdd" -PresentOnly -ErrorAction SilentlyContinue)) { exit 0 } else { exit 1 }'; then
            installed=1
            break
        fi
        sleep 2
    done
    if [ "$installed" -ne 1 ]; then
        ssh_guest 'Get-ScheduledTaskInfo -TaskName "LibreTabDisplayHost" | Format-List LastTaskResult,LastRunTime; Get-Content (Join-Path $env:TEMP "libretab-install.out") -ErrorAction SilentlyContinue' || true
        vm_die "the installed helper did not create the virtual display within 60 s"
    fi

    if ! ssh_guest '$action = (Get-ScheduledTask -TaskName "LibreTabDisplayHost").Actions | Select-Object -First 1; if ($action.Execute -like "*\LibreTab\libretab-display-host.exe") { exit 0 } else { Write-Host $action.Execute; exit 1 }'; then
        vm_die "the installed helper logon task does not run the installed executable"
    fi

    doctor_output=$(ssh_guest '& "C:\Program Files\LibreTab\libretab.exe" doctor 2>&1; exit $LASTEXITCODE' 2>&1) || true
    printf '%s\n' "$doctor_output"
    case "$doctor_output" in
        *"ok   display helper"*) ;;
        *) vm_die "the installed CLI's doctor did not report the display helper" ;;
    esac

    vm_log "running the bundle's uninstall.ps1 from an elevated task"
    ssh_guest 'Unregister-ScheduledTask -TaskName "LibreTabInstaller" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-uninstall-run.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Highest; Register-ScheduledTask -TaskName "LibreTabInstaller" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabInstaller"'
    result=$(wait_scheduled_task LibreTabInstaller)
    ssh_guest 'Get-Content (Join-Path $env:TEMP "libretab-uninstall.out") -ErrorAction SilentlyContinue' || true
    if [ "$result" != "0" ]; then
        vm_die "the bundle's uninstall.ps1 failed (task exit $result)"
    fi

    if ! ssh_guest 'if ((Test-Path "C:\Program Files\LibreTab") -or (Get-ScheduledTask -TaskName "LibreTabDisplayHost" -ErrorAction SilentlyContinue) -or (Get-PnpDevice -InstanceId "SWD\LibreTab\LibreTabIdd" -PresentOnly -ErrorAction SilentlyContinue)) { exit 1 } else { exit 0 }'; then
        vm_die "uninstall.ps1 left the install directory, helper task or display device behind"
    fi
    if ! ssh_guest 'if (Get-ChildItem Cert:\LocalMachine\Root | Where-Object { $_.Subject -eq "CN=LibreTab IddCx Test" }) { exit 1 } else { exit 0 }'; then
        vm_die "uninstall.ps1 left the test certificate trusted"
    fi

    ssh_guest 'Unregister-ScheduledTask -TaskName "LibreTabInstaller" -Confirm:$false -ErrorAction SilentlyContinue; Remove-Item C:\libretab-bundle -Recurse -Force -ErrorAction SilentlyContinue; Remove-Item C:\libretab-install-run.ps1, C:\libretab-uninstall-run.ps1 -Force -ErrorAction SilentlyContinue; exit 0'
    vm_log "the bundle installed to Program Files, started its helper and passed doctor, and uninstall removed it"
    exit 0
fi

if [ "$stage" = dist ]; then
    # Package the Windows release bundle. The driver was built above; dist.ps1
    # signs it, stages the binaries and scripts, and verifies the archive.
    # -NoFfmpeg keeps the packaging check runnable in the VM, which has no
    # FFmpeg development headers; a shipping bundle leaves the default on.
    vm_log "building the Windows release bundle"
    ssh_guest 'Remove-Item C:\libretab-dist -Recurse -Force -ErrorAction SilentlyContinue'
    ssh_guest 'powershell -NoProfile -ExecutionPolicy Bypass -File C:\libretab-host\scripts\windows\dist.ps1 -SkipDriverBuild -NoFfmpeg -DriverProject C:\libretab-driver\LibreTabIdd.vcxproj -OutDir C:\libretab-dist'
    bundle=$(ssh_guest 'Get-ChildItem C:\libretab-dist -Filter *.zip | Select-Object -First 1 -ExpandProperty FullName' | tr -d '\r\n')
    if [ -z "$bundle" ]; then
        vm_die "dist.ps1 did not produce a .zip in C:\\libretab-dist"
    fi
    ssh_guest 'Get-ChildItem C:\libretab-dist -Filter *.zip | Select-Object Name,Length | Format-Table -AutoSize'
    vm_log "the Windows bundle was built and its contents verified"
    exit 0
fi

ssh_guest 'Remove-Item C:\check-display.out -ErrorAction SilentlyContinue; Unregister-ScheduledTask -TaskName "LibreTabDisplayCheck" -Confirm:$false -ErrorAction SilentlyContinue; $a = New-ScheduledTaskAction -Execute "powershell.exe" -Argument "-NoProfile -ExecutionPolicy Bypass -File C:\libretab-run-check.ps1"; $p = New-ScheduledTaskPrincipal -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Highest; Register-ScheduledTask -TaskName "LibreTabDisplayCheck" -Action $a -Principal $p -Force | Out-Null; Start-ScheduledTask -TaskName "LibreTabDisplayCheck"'

result=$(wait_scheduled_task LibreTabDisplayCheck)
ssh_guest 'Get-Content C:\check-display.out'
# A scheduled task reports the script's exit code as its last result. Any
# non-zero value is a failed check even if the output looks incomplete.
if [ "$result" != "0" ]; then
    vm_die "display check failed (task exit $result)"
fi
