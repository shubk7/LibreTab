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

# Create a registry key only when it is missing. Do NOT use `New-Item -Force`
# here: on Windows PowerShell 5.1 that deletes and recreates an existing key and
# fails with "Cannot delete a subkey tree because the subkey does not exist"
# (B-031). Most of these keys already exist on Windows 11.
function Ensure-Key([string]$path) {
    if (-not (Test-Path $path)) {
        New-Item -Path $path -Force | Out-Null
    }
}

try {
    # Keep the console readable while the long capability download runs. This is
    # also part of the repeatable-test tuning, but it must happen first: the
    # guest would otherwise blank the screen for the whole install.
    & powercfg.exe /hibernate off
    foreach ($setting in 'standby-timeout-ac', 'monitor-timeout-ac', 'disk-timeout-ac') {
        & powercfg.exe /change $setting 0
    }

    Write-Step 'installing the OpenSSH Server capability (this can take 15+ minutes)'
    $capability = 'OpenSSH.Server~~~~0.0.1.0'
    $sshd = Join-Path $env:SystemRoot 'System32\OpenSSH\sshd.exe'
    if (-not (Test-Path $sshd)) {
        # Run the install in its own process. DISM allows only one online session
        # at a time, and calling Add-WindowsCapability repeatedly in one process
        # (for example in a retry loop that also calls Get-WindowsCapability)
        # leaves a stale session behind, after which every attempt fails fast.
        # A fresh process with a single call is what actually works; it also
        # keeps the progress output away from this transcript.
        $capLog = Join-Path $env:TEMP 'openssh-capability.log'
        $inner = "Add-WindowsCapability -Online -Name '$capability' *> '$capLog'"
        $proc = Start-Process -FilePath 'powershell.exe' `
            -ArgumentList '-NoProfile', '-ExecutionPolicy', 'Bypass', '-Command', $inner `
            -Wait -PassThru -NoNewWindow
        if ($proc.ExitCode -ne 0 -or -not (Test-Path $sshd)) {
            $detail = if (Test-Path $capLog) { Get-Content $capLog -Raw } else { '(no log)' }
            throw "OpenSSH.Server install failed (exit $($proc.ExitCode)): $detail"
        }
        Write-Step "capability install finished (ssh: $(Test-Path $sshd))"
    }

    Write-Step 'configuring sshd'
    Set-Service -Name sshd -StartupType Automatic
    Start-Service sshd
    Restart-Service sshd

    # The libvirt NIC comes up as an unidentified network, which Windows
    # classifies as Public. The inbox OpenSSH firewall rule is Private-only, so
    # leave it alone and traffic to port 22 is dropped (B-030). Trust the
    # harness network and widen the rule to every profile.
    $profiles = @(Get-NetConnectionProfile -ErrorAction SilentlyContinue)
    if ($profiles.Count -gt 0) {
        $profiles | Set-NetConnectionProfile -NetworkCategory Private
    } else {
        Write-Step 'no network profile yet; widening the firewall rule anyway'
    }
    $sshRule = Get-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -ErrorAction SilentlyContinue
    if ($sshRule) {
        Set-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -Enabled True -Profile Any
    } else {
        New-NetFirewallRule -Name 'OpenSSH-Server-In-TCP' -DisplayName 'OpenSSH Server (sshd)' `
            -Enabled True -Direction Inbound -Protocol TCP -Action Allow -LocalPort 22 `
            -Profile Any | Out-Null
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
    if ($LASTEXITCODE -ne 0) {
        throw "icacls failed to lock down $keyFile (exit $LASTEXITCODE)"
    }

    $sshdConfig = Join-Path $keyDir 'sshd_config'
    (Get-Content $sshdConfig) -replace '^\s*#?\s*PasswordAuthentication\s+.*', 'PasswordAuthentication no' |
        Set-Content -Path $sshdConfig -Encoding ascii
    Restart-Service sshd

    Ensure-Key 'HKLM:\SOFTWARE\OpenSSH'
    New-ItemProperty -Path 'HKLM:\SOFTWARE\OpenSSH' -Name DefaultShell `
        -Value 'C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe' `
        -PropertyType String -Force | Out-Null

    # Let a fresh NVRAM boot this Windows. libvirt chowns an NVRAM file to the
    # qemu user, so the harness cannot copy it for throwaway clones (B-032).
    # OVMF's fallback path is \EFI\BOOT\BOOTX64.EFI on the EFI system partition.
    Write-Step 'installing the UEFI fallback boot loader'
    $esp = 'S:'
    $mounted = $false
    try {
        & mountvol.exe "$esp" /s | Out-Null
        if ($LASTEXITCODE -ne 0) {
            throw "mountvol failed with exit $LASTEXITCODE"
        }
        $mounted = $true
        $bootMgr = Join-Path $esp 'EFI\Microsoft\Boot\bootmgfw.efi'
        if (-not (Test-Path $bootMgr)) {
            throw "not found: $bootMgr"
        }
        $fallbackDir = Join-Path $esp 'EFI\Boot'
        New-Item -ItemType Directory -Force -Path $fallbackDir | Out-Null
        Copy-Item -Force $bootMgr (Join-Path $fallbackDir 'bootx64.efi')
    } finally {
        if ($mounted) {
            & mountvol.exe "$esp" /d | Out-Null
        }
    }

    Write-Step 'tuning the VM for repeatable tests'
    # Device encryption would bind the volume to this run's fresh TPM state.
    Ensure-Key 'HKLM:\SYSTEM\CurrentControlSet\Control\BitLocker'
    New-ItemProperty -Path 'HKLM:\SYSTEM\CurrentControlSet\Control\BitLocker' `
        -Name PreventDeviceEncryption -PropertyType DWord -Value 1 -Force | Out-Null
    # The harness installs drivers (pnputil) and changes boot settings over SSH,
    # both of which need an elevated token. OpenSSH normally hands local
    # administrators a high-integrity token, but disable remote UAC filtering as
    # well so a filtered token can never block a driver test.
    New-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System' `
        -Name LocalAccountTokenFilterPolicy -PropertyType DWord -Value 1 -Force | Out-Null
    # Windows Update must not install drivers over the one under test, nor
    # reboot the VM in the middle of a run.
    Ensure-Key 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU'
    New-ItemProperty -Path 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate\AU' `
        -Name NoAutoUpdate -PropertyType DWord -Value 1 -Force | Out-Null
    Ensure-Key 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching'
    New-ItemProperty -Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\DriverSearching' `
        -Name SearchOrderConfig -PropertyType DWord -Value 0 -Force | Out-Null
    Ensure-Key 'HKLM:\SOFTWARE\Policies\Microsoft\Windows\WindowsUpdate'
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
