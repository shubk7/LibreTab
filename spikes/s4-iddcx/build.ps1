# Build the S4 IddCx sample driver and its SwDevice host app.
#
# Run in the Windows dev VM after `just vm-toolchain win11`. The sample source
# (Microsoft's IddSampleDriver, modified as described in README.md) must be in
# C:\idd\driver, the host app in C:\idd\app. The MS-PL sample itself stays out
# of the repo on purpose; only this build harness is committed.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$root = 'C:\idd'
$vsdev = 'C:\BuildTools\Common7\Tools\VsDevCmd.bat'
$msbuild = 'C:\BuildTools\MSBuild\Current\Bin\MSBuild.exe'
$sdk = '10.0.26100.0'

function Build-Project([string]$project) {
    Write-Host "==> building $project"
    & cmd.exe /c "call `"$vsdev`" -arch=x64 -host_arch=x64 >nul && `"$msbuild`" `"$project`" /m /v:minimal /p:Configuration=Release /p:Platform=x64 /p:WindowsTargetPlatformVersion=$sdk"
    if ($LASTEXITCODE -ne 0) {
        throw "build failed for $project (exit $LASTEXITCODE)"
    }
}

Build-Project "$root\driver\IddSampleDriver.vcxproj"
Build-Project "$root\app\IddSampleApp.vcxproj"

$dll = "$root\driver\x64\Release\IddSampleDriver.dll"
$inf = "$root\driver\x64\Release\IddSampleDriver.inf"
$exe = "$root\app\x64\Release\IddSampleApp.exe"
foreach ($f in @($dll, $inf, $exe)) {
    if (-not (Test-Path $f)) { throw "expected output missing: $f" }
    Write-Host "built: $f"
}

# The WDK build normally stamps DriverVer; if the sample INF still has an empty
# one, Inf2Cat refuses to make a catalog.
$infText = Get-Content $inf -Raw
if ($infText -match '(?m)^DriverVer\s*=\s*$') {
    $infText = $infText -replace '(?m)^DriverVer\s*=\s*$', 'DriverVer=12/07/2026,1.0.0.0'
    Set-Content -Path $inf -Value $infText -Encoding ascii
    Write-Host 'stamped a missing DriverVer'
}

Write-Host 'build ok'
