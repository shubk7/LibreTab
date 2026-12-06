# Provisioning for the LibreTab Windows 11 test VM.
#
# Run by autounattend.xml as the first logon command, from the answer ISO. It
# installs the OpenSSH server, authorizes the harness key, turns off the things
# that make a test VM slow or non-deterministic, and writes
# C:\vm-provisioned.txt. scripts/vm/setup.sh waits for that marker before it
# freezes the base image.
#
# Deliberately self-contained: no network downloads except the OpenSSH feature
# paypload, which Windows Update provides.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

Start-Transcript -Path 'C:\provision.log' -Force | Out-Null

function Write-Step([string]$text) {
    Write-Host "==> $text"
    # Make the transcript useful even if the script later throws.
    Write-Output "[provision] $text"
}

try {
    Write-Step 'waiting for the OpenSSH Server capability (retries for network)'
    $capability = 'OpenSSH.Server~~~~0.0.1.0'
    $installed = $false
    for ($i = 1; $i -le 40; $i++) {
        try {
            $state = (Get-WindowsCapability -Online -Name $capability).State
            if ($state -eq 'Installed') {
                $installed = $true
                break
            }
            Add-WindowsCapability -Online -Name $capability | Out-Null
            if ((Get-WindowsCapability -Online -Name $capability).State -eq 'Installed') {
                $installed = $true
                break
            }
        } catch {
            Write-Host "attempt $i failed: $($_.Exception.Message)"
        }
        Start-Sleep -Seconds 15
    }
    if (-not $installed) {
        throw 'OpenSSH.Server could not be installed (no Windows Update access?)'
    }

    Write-Step 'configuring sshd'
    Set-Service -Name sshd -StartupType Automatic
    Start-Service sshd
    Restart-Service sshd

    if (-not (Get-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -ErrorAction SilentlyContinue)) {
        New-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -DisplayName 'OpenSSH Server (sshd)' `
            -Enabled True -Direction Inbound -Protocol TCP -Action Allow -LocalPort 22 | Out-Null
    }

    Write-Step 'authorizing the harness key'
    $keySource = Join-Path $PSScriptRoot 'authorized_keys'
    if (-not (Test-Path $keySource)) {
        throw "authorized_keys missing next to $PSCommandPath"
    }
    $keyDir = Join-Path $env:ProgramData 'ssh'
    New-Item -ItemType Directory -Force -Path $keyDir | Out-Null
    $keyFile = Join-Path $keyDir 'administrators_authorized_keys'
    Copy-Item -Force $keySource $keyFile
    # Administrators may only be readable by SYSTEM and Administrators, or
    # sshd refuses the file. Well-known SIDs keep this locale-independent.
    & icacls.exe $keyFile /inheritance:r /grant:r '*S-1-5-18:(F)' '*S-1-5-32-544:(F)' | Out-Null

    $sshdConfig = Join-Path $keyDir 'sshd_config'
    (Get-Content $sshdConfig) -replace '^\s*#?\s*PasswordAuthentication\s+.*', 'PasswordAuthentication no' |
        Set-Content -Path $sshdConfig -Encoding ascii
    Restart-Service sshd

    New-ItemProperty -Path 'HKLM:\SOFTWARE\OpenSSH' -Name DefaultShell `
        -Value 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' `
        -PropertyType String -Force | Out-Null

    Write-Step 'tuning the VM for repeatable tests'
    # No suspend/hibernate/fast startup: a cloned base image must boot the same
    # way every run, and the guest is headless.
    & powercfg.exe /hibernate off
    foreach ($setting in 'standby-timeout-ac', 'monitor-timeout-ac', 'disk-timeout-ac') {
        & powercfg.exe /change $setting 0
    }
    # Device encryption would bind the volume to this run's fresh TPM state.
    New-Item -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\BitLocker' -Force | Out-Null
    New-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\BitLocker' `
        -Name PreventDeviceEncryption -PropertyType DWord -Value 1 -Force | Out-Null
    # Windows Update must not install drivers over the one under test, nor
    # reboot the VM in the middle of a run.
    New-Item -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' -Force | Out-Null
    New-ItemProperty -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' `
        -Name NoAutoUpdate -PropertyType DWord -Value 1 -Force | Out-Null
    New-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching' `
        -Name SearchOrderConfig -PropertyType DWord -Value 0 -Force | Out-Null
    New-ItemProperty -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate' `
        -Name ExcludeWUDriversInQualityUpdate -PropertyType DWord -Value 1 -Force | Out-Null

    Write-Step 'writing the readiness marker'
    $os = Get-CimInstance -ClassName Win32_OperatingSystem
    $testsigning = (& bcdedit.exe /enum '{current}' | Select-String 'testsigning') -join ' '
    @(
        'status=ok'
        "provisioned=$((Get-Date).ToUniversalTime().ToString('o'))"
        "caption=$($os.Caption)"
        "version=$($os.Version)"
        "build=$($os.BuildNumber)"
        "arch=$($os.OSArchitecture)"
        "user=$env:USERNAME"
        "testsigning=$testsigning"
    ) | Set-Content -Path 'C:\vm-provisioned.txt' -Encoding ascii

    Write-Step 'done'
    Stop-Transcript | Out-Null
    exit 0
} catch {
    Write-Host "PROVISION FAILED: $($_.Exception.Message)"
    try {
        "failed=$((Get-Date).ToUniversalTime().ToString('o'))" +
        "`nmessage=$($_.Exception.Message)" +
        "`n$($_.ScriptStackTrace)" |
            Set-Content -Path 'C:\vm-provision-failed.txt' -Encoding ascii
    } catch { }
    Stop-Transcript | Out-Null
    exit 1
}
