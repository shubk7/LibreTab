# Smoke suite for the Windows 11 test VM.
#
# Answers one question: is this guest ready to build and load a test-signed
# IddCx driver? It is run by scripts/vm/test.sh, which parses the CHECK lines
# and turns them into the JSON result. Keep every check fast and side-effect
# free; the base image is frozen, so this runs on a throwaway overlay.

$ErrorActionPreference = 'Continue'
$ProgressPreference = 'SilentlyContinue'

function Check([string]$name, [bool]$ok, [string]$message) {
    $verdict = if ($ok) { 'PASS' } else { 'FAIL' }
    Write-Output ("CHECK`t{0}`t{1}`t{2}" -f $name, $verdict, $message)
}

$os = Get-CimInstance -ClassName Win32_OperatingSystem
$bcd = & bcdedit.exe /enum '{current}' 2>&1 | Out-String
$computer = Get-CimInstance -ClassName Win32_ComputerSystem
$cpus = (Get-CimInstance -ClassName Win32_Processor |
    Measure-Object -Property NumberOfLogicalProcessors -Sum).Sum

Check 'windows_11' ($os.Caption -match 'Windows 11') "$($os.Caption) $($os.Version) build $($os.BuildNumber)"
Check 'architecture' ($os.OSArchitecture -eq '64-bit') "$($os.OSArchitecture)"
Check 'cpu_count' ($cpus -ge 2) "$cpus logical processors"
Check 'memory' ($computer.TotalPhysicalMemory -ge 4GB) "$([math]::Round($computer.TotalPhysicalMemory / 1GB, 1)) GB"

# Test signing must be on and take effect at boot, or no development driver
# can load. The setting is made in the answer file's specialize pass.
# Use the -match result directly: a scalar's .Count is 1 even for $false, so
# "($x -match ...).Count -gt 0" would always pass.
$testSigning = [bool]($bcd -match 'testsigning\s+Yes')
Check 'test_signing' $testSigning `
    (($bcd -split "`n" | Select-String 'testsigning').Line -join '; ')

# Secure Boot and VBS/HVCI would reject a test-signed driver.
$secureBoot = $null
try { $secureBoot = Confirm-SecureBootUEFI } catch { $secureBoot = $false }
Check 'secure_boot_off' ($secureBoot -eq $false) "secure boot enabled: $secureBoot"

$vbs = $null
try {
    $vbs = (Get-CimInstance -Namespace 'root\Microsoft\Windows\DeviceGuard' `
        -ClassName Win32_DeviceGuard -ErrorAction Stop).VirtualizationBasedSecurityStatus
} catch { }
Check 'vbs_off' ($null -eq $vbs -or $vbs -eq 0) "VBS status: $(if ($null -eq $vbs) { 'unavailable' } else { $vbs })"

$tpm = $null
try { $tpm = Get-Tpm } catch { }
$tpmReady = $null -ne $tpm -and $tpm.TpmReady
Check 'tpm_ready' $tpmReady "TPM ready: $tpmReady"

# The harness reaches the guest over sshd with a key; password auth is off.
$sshd = Get-Service -Name sshd -ErrorAction SilentlyContinue
Check 'sshd_running' ($null -ne $sshd -and $sshd.Status -eq 'Running') `
    "sshd: $(if ($null -eq $sshd) { 'missing' } else { $sshd.Status })"

$isAdmin = ([Security.Principal.WindowsPrincipal] [Security.Principal.WindowsIdentity]::GetCurrent()
).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
Check 'admin_user' $isAdmin "user $env:USERNAME administrator: $isAdmin"

# Being in Administrators is not enough: a UAC-filtered (medium-integrity) token
# cannot install a driver. SSH normally yields a high-integrity token; check the
# integrity level explicitly so a driver test never fails for this reason.
$whoami = & whoami.exe /groups 2>&1 | Out-String
$elevated = [bool]($whoami -match 'S-1-16-12288|S-1-16-16384')
Check 'token_elevated' $elevated "high-integrity token: $elevated"

# IddCx is a UMDF class extension; WudfRd is the reflector driver that hosts
# it. Both must exist before a minimal IddCx driver can load.
$iddcx = @(
    Get-ChildItem -Path (Join-Path $env:SystemRoot 'System32') -Filter 'IddCx*.dll' -ErrorAction SilentlyContinue
    Get-ChildItem -Path (Join-Path $env:SystemRoot 'System32\drivers\UMDF') -Filter 'IddCx*.dll' -ErrorAction SilentlyContinue
)
$wudf = Get-CimInstance -ClassName Win32_SystemDriver -Filter "Name='WudfRd'" -ErrorAction SilentlyContinue
Check 'iddcx_present' ($iddcx.Count -gt 0 -and $null -ne $wudf) `
    "dll: $(($iddcx | Select-Object -ExpandProperty Name) -join ', '); WudfRd: $($null -ne $wudf)"

$pnputil = Get-Command pnputil.exe -ErrorAction SilentlyContinue
$bcdedit = Get-Command bcdedit.exe -ErrorAction SilentlyContinue
Check 'driver_tools' ($null -ne $pnputil -and $null -ne $bcdedit) `
    "pnputil: $($null -ne $pnputil); bcdedit: $($null -ne $bcdedit)"

$free = (Get-PSDrive -Name C).Free / 1GB
Check 'disk_free' ($free -ge 10) "$([math]::Round($free, 1)) GB free on C:"
