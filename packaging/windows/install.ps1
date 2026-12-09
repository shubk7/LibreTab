# Install LibreTab on Windows from this bundle.
#
# Run from an elevated PowerShell prompt. It copies the binaries, trusts and
# stages the (test-signed) IddCx driver package, and registers the privileged
# display helper as a per-user logon task. The daemon and dashboard stay
# user-mode; only the helper runs elevated, and only it touches the driver.
#
# Usage: powershell -ExecutionPolicy Bypass -File install.ps1 [-InstallDir DIR] [-NoDriver] [-NoStart] -TrustTestCertificate
#Requires -RunAsAdministrator
param(
    [string]$InstallDir = (Join-Path $env:ProgramFiles 'LibreTab'),
    [switch]$NoDriver,
    [switch]$NoStart,
    [switch]$TrustTestCertificate
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$taskName = 'LibreTabDisplayHost'
$certSubject = 'CN=LibreTab IddCx Test'
$user = [Security.Principal.WindowsIdentity]::GetCurrent().Name

function Write-Step([string]$message) {
    Write-Host "==> $message"
}

function Assert-Admin {
    $principal = New-Object Security.Principal.WindowsPrincipal(
        [Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        throw 'install.ps1 must run from an elevated PowerShell prompt (Run as administrator)'
    }
}

function Stop-Helper {
    Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue |
        Stop-ScheduledTask -ErrorAction SilentlyContinue
    Get-Process -Name 'libretab-display-host' -ErrorAction SilentlyContinue |
        Stop-Process -Force -ErrorAction SilentlyContinue
}

Assert-Admin

$bundleBin = Join-Path $PSScriptRoot 'bin'
foreach ($name in @('libretabd.exe', 'libretab.exe', 'libretab-gui.exe', 'libretab-display-host.exe')) {
    if (-not (Test-Path (Join-Path $bundleBin $name))) {
        throw "missing $bundleBin\$name; extract the whole bundle and run install.ps1 from its root"
    }
}

# A running helper holds the old executable and the bound driver. Stop it
# before replacing either.
Write-Step 'stopping the previous helper'
Stop-Helper

Write-Step "installing binaries into $InstallDir"
New-Item -ItemType Directory -Force $InstallDir | Out-Null
Copy-Item (Join-Path $bundleBin '*.exe') $InstallDir -Force

if (-not $NoDriver) {
    $driver = Join-Path $PSScriptRoot 'driver'
    $inf = Join-Path $driver 'LibreTabIdd.inf'
    $cer = Join-Path $driver 'LibreTabIdd.cer'
    foreach ($file in @($inf, $cer)) {
        if (-not (Test-Path $file)) { throw "missing $file in the bundle" }
    }

    # The driver in this bundle is test-signed with a throwaway certificate.
    # Windows only loads test-signed drivers when test signing is enabled.
    $testSigning = (& bcdedit.exe /enum '{current}' | Select-String -Pattern 'testsigning\s+Yes') -ne $null
    if (-not $testSigning) {
        throw 'test signing is not enabled. Run "bcdedit /set testsigning on" as administrator, reboot, then run install.ps1 again (or pass -NoDriver to install only the user-mode binaries)'
    }
    if (-not $TrustTestCertificate) {
        throw 'this bundle''s driver is test-signed. Re-run with -TrustTestCertificate to trust the bundled development certificate, or pass -NoDriver to install only the user-mode binaries'
    }

    Write-Step "trusting the test driver certificate $certSubject"
    Write-Warning "$certSubject is a development certificate, not a production signing identity. Only install this bundle on a machine you use for testing."
    foreach ($store in @('Root', 'TrustedPublisher')) {
        Import-Certificate -FilePath $cer -CertStoreLocation "Cert:\LocalMachine\$store" | Out-Null
    }

    Write-Step 'staging and installing the display driver'
    & pnputil.exe /add-driver $inf /install
    if ($LASTEXITCODE -eq 3010) {
        throw 'pnputil needs a reboot to finish the driver install; reboot, then run install.ps1 again'
    }
    # 0x103 (259, ERROR_NO_MORE_ITEMS) means the package was already staged and
    # no device or driver changed. On a first install the SwDeviceCreate host
    # creates the device after this script, so "no matching device" also lands
    # here; PnP binds the staged package when the device appears.
    if ($LASTEXITCODE -ne 0 -and $LASTEXITCODE -ne 259) {
        throw "pnputil failed to install $inf (exit $LASTEXITCODE)"
    }
}

# The helper must run elevated (SwDeviceCreate is administrator-only) but is
# started by Task Scheduler at logon, so there is no UAC prompt per session.
# RunLevel Highest is what the driver access check requires.
Write-Step "registering the display helper logon task for $user"
$helper = Join-Path $InstallDir 'libretab-display-host.exe'
$action = New-ScheduledTaskAction -Execute $helper -WorkingDirectory $InstallDir
$trigger = New-ScheduledTaskTrigger -AtLogOn -User $user
$principal = New-ScheduledTaskPrincipal -UserId $user -LogonType Interactive -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet `
    -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
    -ExecutionTimeLimit (New-TimeSpan -Seconds 0) `
    -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger `
    -Principal $principal -Settings $settings -Force | Out-Null

if (-not $NoStart) {
    Start-ScheduledTask -TaskName $taskName
}

$bin = $InstallDir
Write-Host @"
LibreTab is installed in $bin

Start the daemon (user session, not elevated):
  & "$bin\libretabd.exe" --display iddcx

Then open the dashboard in another terminal:
  & "$bin\libretab-gui.exe"

The display helper starts with your session. If you installed the driver for
the first time, a reboot may be required before the monitor appears.
"@
