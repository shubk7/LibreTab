# Build, test-sign and install the S4 IddCx sample driver, then start the app
# that creates the software device.
#
# Run in the Windows dev VM after build.ps1. Everything here is test-signed
# with a certificate trusted only inside this throwaway VM.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$root = 'C:\idd'
$release = "$root\driver\x64\Release"
# MSBuild copies the INF, the DLL and the catalog into a package folder named
# after the driver; that is the directory pnputil and Inf2Cat expect.
$pkg = Join-Path $release 'IddSampleDriver'
if (-not (Test-Path (Join-Path $pkg 'IddSampleDriver.inf'))) { $pkg = $release }
$dll = Join-Path $pkg 'IddSampleDriver.dll'
$inf = Join-Path $pkg 'IddSampleDriver.inf'

$app = "$root\app\x64\Release\IddSampleApp.exe"
$signtool = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\signtool.exe'
# Inf2Cat is a 32-bit tool and only ships in the x86 kit directory.
$inf2cat = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x86\Inf2Cat.exe'
$subject = 'CN=LibreTab IddCx Test'
$cer = 'C:\idd\libretab-test.cer'

foreach ($f in @($dll, $inf, $app, $signtool, $inf2cat)) {
    if (-not (Test-Path $f)) { throw "missing $f" }
}

# A self-signed code-signing certificate, trusted only inside this throwaway VM.
# Sign by thumbprint from the machine store: signtool's /f (PFX import) path
# fails with NTE_PERM for a key created in the machine key store.
$cert = Get-ChildItem Cert:\LocalMachine\My |
    Where-Object { $_.Subject -eq $subject } |
    Select-Object -First 1
if (-not $cert) {
    Write-Host "==> creating test certificate $subject"
    $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject $subject `
        -CertStoreLocation Cert:\LocalMachine\My -KeyUsage DigitalSignature `
        -NotAfter (Get-Date).AddYears(2) `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3')
}
Remove-Item $cer -ErrorAction SilentlyContinue
Export-Certificate -Cert $cert -FilePath $cer | Out-Null
foreach ($store in @('Root', 'TrustedPublisher')) {
    Import-Certificate -FilePath $cer -CertStoreLocation "Cert:\LocalMachine\$store" | Out-Null
}
$thumbprint = $cert.Thumbprint

Write-Host '==> signing the driver binary'
& $signtool sign /fd SHA256 /sha1 $thumbprint /s My /sm $dll
if ($LASTEXITCODE -ne 0) { throw "signtool failed on the dll (exit $LASTEXITCODE)" }

Write-Host '==> generating and signing the catalog'
# Inf2Cat names OS targets by Windows release; 10_X64 is the generic Windows 10
# target, 10_GE_X64 is Germanium (24H2/26100). Try both.
$catMade = $false
foreach ($os in @('10_GE_X64', '10_X64')) {
    & $inf2cat /driver:$pkg "/os:$os" /verbose
    if ($LASTEXITCODE -eq 0) { $catMade = $true; break }
    Write-Host "Inf2Cat rejected /os:$os (exit $LASTEXITCODE)"
}
if (-not $catMade) { throw 'Inf2Cat failed for every OS target' }
$cat = Get-ChildItem $pkg -Filter *.cat | Select-Object -First 1
if (-not $cat) { throw 'Inf2Cat produced no catalog' }
& $signtool sign /fd SHA256 /sha1 $thumbprint /s My /sm $cat.FullName
if ($LASTEXITCODE -ne 0) { throw "signtool failed on the catalog (exit $LASTEXITCODE)" }

Write-Host '==> installing the driver package'
& pnputil.exe /add-driver $inf /install
if ($LASTEXITCODE -ne 0) { throw "pnputil failed (exit $LASTEXITCODE)" }

# The sample is root-enumerated: the INF alone creates no device node, so the
# app calls SwDeviceCreate and holds it open until the process is killed.
# Run it from a scheduled task: a process started directly over SSH dies with
# the SSH session, which removes the software device again.
Write-Host '==> creating the software device'
Get-Process IddSampleApp -ErrorAction SilentlyContinue | Stop-Process -Force
Unregister-ScheduledTask -TaskName 'LibreTabIddSampleApp' -Confirm:$false -ErrorAction SilentlyContinue
$action = New-ScheduledTaskAction -Execute $app
$principal = New-ScheduledTaskPrincipal -UserId 'SYSTEM' -LogonType ServiceAccount
Register-ScheduledTask -TaskName 'LibreTabIddSampleApp' -Action $action -Principal $principal -Force | Out-Null
Start-ScheduledTask -TaskName 'LibreTabIddSampleApp'
Start-Sleep -Seconds 8
$proc = Get-Process IddSampleApp -ErrorAction SilentlyContinue
if (-not $proc) { throw 'IddSampleApp did not stay running' }
Write-Host "app pid=$($proc.Id)"

Write-Host '==> monitor devices'
Get-PnpDevice -Class Monitor -PresentOnly |
    Format-Table -AutoSize FriendlyName, Status, InstanceId | Out-String | Write-Host

Write-Host '==> display adapters'
Get-PnpDevice -Class Display -PresentOnly |
    Format-Table -AutoSize FriendlyName, Status, InstanceId | Out-String | Write-Host

Write-Host 'install ok'
