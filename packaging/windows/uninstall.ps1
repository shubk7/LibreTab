# Remove LibreTab from this machine.
#
# Stops the helper task and processes, removes the virtual display device and
# the staged driver package, removes the test-signing certificate that
# install.ps1 trusted, and deletes the install directory. The user data
# directory (trust store, pairings, settings) is kept.
#
# Usage: powershell -ExecutionPolicy Bypass -File uninstall.ps1 [-InstallDir DIR]
#Requires -RunAsAdministrator
param(
    [string]$InstallDir = (Join-Path $env:ProgramFiles 'LibreTab')
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$taskName = 'LibreTabDisplayHost'
$certSubject = 'CN=LibreTab IddCx Test'
$deviceId = 'SWD\LibreTab\LibreTabIdd'

function Write-Step([string]$message) {
    Write-Host "==> $message"
}

function Assert-Admin {
    $principal = New-Object Security.Principal.WindowsPrincipal(
        [Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'uninstall.ps1 must run from an elevated PowerShell prompt (Run as administrator)'
    }
}

Assert-Admin

Write-Step 'stopping the display helper'
Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue |
    Stop-ScheduledTask -ErrorAction SilentlyContinue
Get-Process -Name 'libretab-display-host' -ErrorAction SilentlyContinue |
    Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 2
Unregister-ScheduledTask -TaskName $taskName -Confirm:$false -ErrorAction SilentlyContinue

Write-Step 'removing the virtual display device'
$device = Get-PnpDevice -InstanceId $deviceId -PresentOnly -ErrorAction SilentlyContinue
if ($device) {
    & pnputil.exe /remove-device $deviceId
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "pnputil could not remove $deviceId (exit $LASTEXITCODE); reboot to finish"
    }
}

Write-Step 'deleting the LibreTab driver package'
$packages = Get-WindowsDriver -Online -ErrorAction SilentlyContinue |
    Where-Object { $_.OriginalFileName -like '*libretabidd.inf' }
foreach ($package in $packages) {
    & pnputil.exe /delete-driver $package.Driver /uninstall
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "pnputil could not delete $($package.Driver) (exit $LASTEXITCODE); reboot to finish"
    }
}

Write-Step "removing the test certificate $certSubject"
foreach ($store in @('Root', 'TrustedPublisher')) {
    Get-ChildItem "Cert:\LocalMachine\$store" |
        Where-Object { $_.Subject -eq $certSubject } |
        Remove-Item -Force -ErrorAction SilentlyContinue
}

if (Test-Path $InstallDir) {
    Write-Step "deleting $InstallDir"
    Remove-Item $InstallDir -Recurse -Force
}

$dataDir = Join-Path $env:LOCALAPPDATA 'LibreTab'
Write-Host @"
LibreTab was removed from this machine.

The trust store and paired tablets were kept in:
  $dataDir
Delete that directory only if you also want to forget every pairing.
"@
