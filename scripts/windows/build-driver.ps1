# Build the LibreTab indirect display driver with Visual Studio Build Tools.
#
# Runs on Windows (the driver VM or a developer machine with the WDK toolset
# installed, see `just vm-toolchain`). The project's INF is stamped and a
# signed catalog is produced by the WDK targets; signing the binaries
# themselves is a separate step (`install-driver.ps1`).
#
# Usage: build-driver.ps1 -Project <path to LibreTabIdd.vcxproj> [-Configuration Release]

param(
    [Parameter(Mandatory = $true)]
    [string]$Project,
    [string]$Configuration = 'Release',
    [string]$Platform = 'x64'
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

# The dev VM installs Visual Studio Build Tools to C:\BuildTools. A full
# Visual Studio (a developer machine or a GitHub runner) is found through
# vswhere instead, so the same script works in both.
$msbuild = 'C:\BuildTools\MSBuild\Current\Bin\MSBuild.exe'
if (-not (Test-Path $msbuild)) {
    $vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
    if (Test-Path $vswhere) {
        # Prefer VS 2022, the version the WDK 26100 toolset registers for
        # (B-058); fall back to whatever is installed otherwise.
        $msbuild = & $vswhere -latest -products * -version '[17.0,18.0)' `
            -requires Microsoft.Component.MSBuild -find 'MSBuild\**\Bin\MSBuild.exe' |
            Select-Object -First 1
        if (-not $msbuild) {
            $msbuild = & $vswhere -latest -products * -requires Microsoft.Component.MSBuild `
                -find 'MSBuild\**\Bin\MSBuild.exe' | Select-Object -First 1
        }
    }
}
if (-not $msbuild -or -not (Test-Path $msbuild)) {
    throw "MSBuild not found; install the WDK toolchain ('just vm-toolchain win11', or scripts/windows/ci-toolchain.ps1 on a full Visual Studio)"
}

$projectPath = (Resolve-Path $Project).Path
Write-Host "==> building $projectPath ($Configuration|$Platform)"
& $msbuild $projectPath /m /nologo /v:minimal `
    "/p:Configuration=$Configuration" "/p:Platform=$Platform"
if ($LASTEXITCODE -ne 0) {
    throw "MSBuild failed with exit $LASTEXITCODE"
}

# The WDK targets copy the DLL, the stamped INF and the generated catalog into
# a package directory named after the driver. That is what pnputil consumes.
$projectDir = Split-Path -Parent $projectPath
$package = Join-Path $projectDir "$Platform\$Configuration\LibreTabIdd"
if (-not (Test-Path (Join-Path $package 'LibreTabIdd.inf'))) {
    throw "build finished but $package does not contain LibreTabIdd.inf"
}

Write-Host "package=$package"
Get-ChildItem $package | ForEach-Object { Write-Host "  $($_.Name)" }
