# Prepare a Windows CI runner (or any full Visual Studio machine) to build the
# LibreTab IddCx driver: Windows 11 SDK 26100, the matching WDK and the
# WindowsUserModeDriver10.0 MSBuild toolset.
#
# `just vm-toolchain win11` covers the dev VM (Visual Studio Build Tools in
# C:\BuildTools). This script is the same idea for a machine with a full
# Visual Studio 2022, such as `windows-latest` on GitHub Actions: vswhere
# finds the installation, and only the missing kits are downloaded.
#
# Versions stay pinned to the 26100 kit pair (see toolchain.ps1 for why).
# Nothing is copied from a sample: the installers are Microsoft's own links.
#
# Usage: pwsh scripts/windows/ci-toolchain.ps1

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$sdkVersion = '10.0.26100.0'
$kits = 'C:\Program Files (x86)\Windows Kits\10'
# The WDK keeps its versioned headers under um\iddcx\<version>\ (B-037).
$iddcx = Join-Path $kits "Include\$sdkVersion\um\iddcx"
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"

function Write-Step([string]$text) {
    Write-Host "==> $text"
}

function Save-File([string]$url, [string]$out) {
    Write-Step "downloading $url"
    Invoke-WebRequest -Uri $url -OutFile $out -UseBasicParsing
}

function Invoke-Installer([string]$exe, [string[]]$arguments, [string]$what) {
    Write-Step "installing $what (this can take several minutes)"
    $proc = Start-Process -FilePath $exe -ArgumentList $arguments -Wait -PassThru -NoNewWindow
    # 0 = success, 3010 = success but a reboot is pending.
    if ($proc.ExitCode -ne 0 -and $proc.ExitCode -ne 3010) {
        throw "$what installer failed with exit $($proc.ExitCode)"
    }
}

if (-not (Test-Path $vswhere)) {
    throw "vswhere was not found at $vswhere; this script needs a full Visual Studio 2022 (the dev VM uses 'just vm-toolchain win11' instead)"
}

# Pin Visual Studio 2022: the WDK 26100 extension registers the driver toolset
# for VS 2022, and windows-latest now installs VS 18 instead (B-058).
$vsArgs = @('-latest', '-products', '*', '-version', '[17.0,18.0)', '-requires', 'Microsoft.Component.MSBuild')
$vsPath = & $vswhere @vsArgs -property installationPath
if (-not $vsPath) {
    throw 'no Visual Studio 2022 with MSBuild was found; the WDK 26100 toolset needs VS 2022'
}
# The VC directory is v170 on VS 2022; do not hardcode it in case that changes.
$toolset = Get-ChildItem (Join-Path $vsPath 'MSBuild\Microsoft\VC') -Directory -ErrorAction SilentlyContinue |
    ForEach-Object { Join-Path $_.FullName 'Platforms\x64\PlatformToolsets\WindowsUserModeDriver10.0' } |
    Where-Object { Test-Path $_ } | Select-Object -First 1
Write-Step "Visual Studio: $vsPath"

if (-not (Test-Path (Join-Path $kits "Include\$sdkVersion\um\Windows.h"))) {
    $sdkInstaller = Join-Path $env:TEMP 'winsdksetup.exe'
    # 2338977 is the Windows 11 SDK 26100 link from Microsoft's "Other WDK
    # downloads" page. No /features argument: the 26100.6901 bundle dropped it
    # and exits 1001 (B-036). The quiet default includes the headers and tools.
    Save-File 'https://go.microsoft.com/fwlink/?linkid=2338977' $sdkInstaller
    Invoke-Installer $sdkInstaller @('/quiet', '/norestart') 'Windows SDK 26100'
} else {
    Write-Step "SDK $sdkVersion already present"
}

if (-not (Test-Path $iddcx)) {
    $wdkInstaller = Join-Path $env:TEMP 'wdksetup.exe'
    # 2335869 is the WDK 26100.6584 link from the same page. With a full Visual
    # Studio present, the setup also installs the VS extension that registers
    # the WindowsUserModeDriver10.0 toolset.
    Save-File 'https://go.microsoft.com/fwlink/?linkid=2335869' $wdkInstaller
    Invoke-Installer $wdkInstaller @('/quiet', '/norestart') 'Windows Driver Kit 26100'
} else {
    Write-Step 'WDK (IddCx.h) already present'
}

if (-not (Test-Path $iddcx)) {
    throw "IddCx headers are still missing at $iddcx after the kit install"
}
if (-not $toolset) {
    throw 'the WindowsUserModeDriver10.0 toolset is missing after the WDK install; the WDK 26100 extension only registers it for Visual Studio 2022'
}

$msbuild = & $vswhere @vsArgs -find 'MSBuild\**\Bin\MSBuild.exe' | Select-Object -First 1
Write-Step "MSBuild: $msbuild"
Write-Step "IddCx headers: $iddcx"
Write-Step "Driver toolset: $toolset"
Write-Step 'toolchain ready'
