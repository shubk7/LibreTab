# Test-sign and install the LibreTab IddCx driver package.
#
# Runs in the Windows dev VM (or a developer machine with test signing on).
# Re-signs the DLL with a self-signed certificate, regenerates the catalog
# (signing changes the DLL hash), signs the catalog and stages the package in
# the driver store.
#
# The host's SoftwareDevice wrapper creates the PnP device separately
# (start-device-host.ps1 in the VM loop). -ReplaceExisting stops that host,
# removes any previous test device and every staged LibreTab package first, so
# a rebuilt DLL can be installed without a reboot.
#
# -SignOnly signs and exports the certificate but does not touch the driver
# store; the release bundle uses it to sign the package file it ships.
#
# Usage: install-driver.ps1 -Package <package dir> [-ReplaceExisting] [-SignOnly]

param(
    [Parameter(Mandatory = $true)]
    [string]$Package,
    [switch]$ReplaceExisting,
    [switch]$SignOnly
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$signtool = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x64\signtool.exe'
# Inf2Cat is a 32-bit tool and only ships in the x86 kit directory (spike S4).
$inf2cat = 'C:\Program Files (x86)\Windows Kits\10\bin\10.0.26100.0\x86\Inf2Cat.exe'
$subject = 'CN=LibreTab IddCx Test'
$cer = Join-Path $env:TEMP 'libretab-test.cer'

$dll = Join-Path $Package 'LibreTabIdd.dll'
$inf = Join-Path $Package 'LibreTabIdd.inf'
foreach ($f in @($dll, $inf, $signtool, $inf2cat)) {
    if (-not (Test-Path $f)) { throw "missing $f" }
}

if ($ReplaceExisting -and -not $SignOnly) {
    # Replacing a bound UMDF driver needs a reboot because the loaded DLL
    # cannot be overwritten. Removing the test device first unloads it, and
    # deleting the staged copies keeps repeated dev installs from piling up
    # oemN packages (pnputil then reports 3010 "reboot required").
    Write-Host '==> removing the previous device host and driver packages'
    # A scheduled task owns the software device between harness invocations.
    # Stop it before replacing the DLL: closing its handle removes the device
    # and unloads the UMDF driver.
    Get-ScheduledTask -TaskName 'LibreTabDeviceHost' -ErrorAction SilentlyContinue |
        Stop-ScheduledTask -ErrorAction SilentlyContinue
    Get-Process -Name 'swdevice' -ErrorAction SilentlyContinue |
        Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Seconds 2

    # DEVGEN is the pre-S5 harness device; SWD is the production Rust host.
    # Only remove present devices: a closed software device leaves a harmless
    # phantom registry node that PnP reuses on the next creation.
    foreach ($id in @('ROOT\DEVGEN\LIBRETABIDD', 'SWD\LibreTab\LibreTabIdd')) {
        $instance = Get-PnpDevice -InstanceId $id -PresentOnly -ErrorAction SilentlyContinue
        if ($instance) {
            & pnputil.exe /remove-device $id
            if ($LASTEXITCODE -ne 0) { throw "pnputil remove-device $id failed (exit $LASTEXITCODE)" }
        }
    }
    $packages = Get-WindowsDriver -Online |
        Where-Object { $_.OriginalFileName -like '*libretabidd.inf' }
    foreach ($pkg in $packages) {
        Write-Host "    deleting $($pkg.Driver)"
        & pnputil.exe /delete-driver $pkg.Driver /uninstall
        if ($LASTEXITCODE -ne 0) { throw "pnputil delete-driver $($pkg.Driver) failed (exit $LASTEXITCODE)" }
    }
}

# A self-signed code-signing certificate, trusted only inside this throwaway VM.
# Sign by thumbprint from the machine store: signtool's /f (PFX import) path
# fails with NTE_PERM for keys created in the machine key store.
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

Write-Host '==> regenerating and signing the catalog'
$catMade = $false
foreach ($os in @('10_GE_X64', '10_X64')) {
    & $inf2cat /driver:$Package "/os:$os" /verbose
    if ($LASTEXITCODE -eq 0) { $catMade = $true; break }
    Write-Host "Inf2Cat rejected /os:$os (exit $LASTEXITCODE)"
}
if (-not $catMade) { throw 'Inf2Cat failed for every OS target' }
$cat = Get-ChildItem $Package -Filter *.cat | Select-Object -First 1
if (-not $cat) { throw 'Inf2Cat produced no catalog' }
& $signtool sign /fd SHA256 /sha1 $thumbprint /s My /sm $cat.FullName
if ($LASTEXITCODE -ne 0) { throw "signtool failed on the catalog (exit $LASTEXITCODE)" }

if ($SignOnly) {
    Write-Host "signed package: $Package"
    Write-Host "certificate: $cer"
    exit 0
}

Write-Host '==> staging the driver package'
& pnputil.exe /add-driver $inf
if ($LASTEXITCODE -ne 0) { throw "pnputil failed (exit $LASTEXITCODE)" }

# The software device is created after this script by the Rust host. PnP binds
# the staged package automatically when that device appears.
Write-Host '==> installing the driver package'
& pnputil.exe /add-driver $inf /install
if ($LASTEXITCODE -eq 3010) {
    throw 'pnputil needs a reboot to finish the install; reboot the guest and run install again'
}
if ($LASTEXITCODE -ne 0) { throw "pnputil install failed (exit $LASTEXITCODE)" }

Write-Host 'install ok'
