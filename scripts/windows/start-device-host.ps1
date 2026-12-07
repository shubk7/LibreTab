# Start the Rust SoftwareDevice host in the elevated interactive session.
#
# The process must outlive the SSH command that started it: exiting closes the
# software-device handle and removes the monitor. A scheduled task provides
# that lifetime in the dev VM. stop/replace is handled by install-driver.ps1.
#
# Usage: start-device-host.ps1 -Executable <path to swdevice.exe>

param(
    [Parameter(Mandatory = $true)]
    [string]$Executable
)

$ErrorActionPreference = 'Stop'
$taskName = 'LibreTabDeviceHost'
# Must match IddCxDevice in crates/libretab-display/src/swdevice.rs.
$instanceId = 'SWD\LibreTab\LibreTabIdd'

if (-not (Test-Path $Executable)) { throw "device host not found: $Executable" }

Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue |
    Stop-ScheduledTask -ErrorAction SilentlyContinue
Get-Process -Name 'swdevice' -ErrorAction SilentlyContinue |
    Stop-Process -Force -ErrorAction SilentlyContinue

# Highest is required: SwDeviceCreate returns E_ACCESSDENIED for a limited
# token (S5). Interactive keeps the process alive after SSH disconnects.
$action = New-ScheduledTaskAction -Execute $Executable -WorkingDirectory (Split-Path $Executable)
$principal = New-ScheduledTaskPrincipal `
    -UserId "$env:COMPUTERNAME\$env:USERNAME" -LogonType Interactive -RunLevel Highest
Register-ScheduledTask -TaskName $taskName -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask -TaskName $taskName

$deadline = (Get-Date).AddSeconds(30)
do {
    Start-Sleep -Seconds 1
    $device = Get-PnpDevice -InstanceId $instanceId -PresentOnly -ErrorAction SilentlyContinue
    if ($device -and $device.Status -eq 'OK') {
        Write-Host "device host running: $instanceId"
        exit 0
    }
    $info = Get-ScheduledTaskInfo -TaskName $taskName
    if ($info.LastTaskResult -ne 0 -and $info.LastTaskResult -ne 267009) {
        # 267009 (0x41301) means the task is still running, which is expected
        # because the host holds the device until stopped.
        $code = '0x{0:X8}' -f $info.LastTaskResult
        throw "device host exited early ($code); run $Executable elevated for the error"
    }
} while ((Get-Date) -lt $deadline)

Stop-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
Get-Process -Name 'swdevice' -ErrorAction SilentlyContinue |
    Stop-Process -Force -ErrorAction SilentlyContinue
throw "the LibreTab device did not reach Status=OK within 30 seconds (last state: $($device.Status), $($device.Problem))"
