# Install the Windows driver toolchain in the persistent dev VM.
#
# Run by scripts/vm/toolchain.sh over SSH. Installs Visual Studio 2022 Build
# Tools (C++ workload plus the driver toolset and Spectre libraries), the
# Windows 11 SDK, the matching WDK and the repo-pinned Rust toolchain, then
# writes C:\toolchain-done.txt.
# Idempotent: each step is skipped when its output already exists, so a re-run
# only fills gaps.
#
# Versions are pinned to the 26100 kit on purpose. The SDK and the WDK must have
# the same build number, and 26100 is the VS 2022 pair (see Microsoft's "Other
# WDK downloads"). A driver built against 26100 loads on later Windows builds,
# including this VM.
#
# Nothing here is copied from a sample: the tools are Microsoft's, installed
# from Microsoft's own download links.

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
Start-Transcript -Path 'C:\toolchain.log' -Force | Out-Null

$sdkVersion = '10.0.26100.0'
$kits = 'C:\Program Files (x86)\Windows Kits\10'
$msbuild = 'C:\BuildTools\MSBuild\Current\Bin\MSBuild.exe'
# The driver projects use the WindowsUserModeDriver10.0 platform toolset. It is
# a Visual Studio component, not part of the kit, and the Build Tools product
# has its own component id (B-038).
$toolset = 'C:\BuildTools\MSBuild\Microsoft\VC\v170\Platforms\x64\PlatformToolsets\WindowsUserModeDriver10.0'
$vsSetup = 'C:\Program Files (x86)\Microsoft Visual Studio\Installer\setup.exe'
# The WDK keeps its versioned headers under um\iddcx\<version>\, not directly in
# um\ (B-037).
$iddcx = Join-Path $kits "Include\$sdkVersion\um\iddcx"
# Keep in sync with rust-toolchain.toml. The Software Device host and the
# future Windows daemon are built in this same guest.
$rustChannel = '1.99.1'
$rustup = Join-Path $env:USERPROFILE '.cargo\bin\rustup.exe'
$rustc = Join-Path $env:USERPROFILE '.cargo\bin\rustc.exe'

function Write-Step([string]$text) {
    Write-Host "==> $text"
}

function Save-File([string]$url, [string]$out) {
    Write-Step "downloading $url"
    Invoke-WebRequest -Uri $url -OutFile $out -UseBasicParsing
}

function Invoke-Installer([string]$exe, [string[]]$arguments, [string]$what) {
    Write-Step "installing $what (this can take 20+ minutes)"
    $proc = Start-Process -FilePath $exe -ArgumentList $arguments -Wait -PassThru -NoNewWindow
    # 0 = success, 3010 = success but a reboot is pending. The VM is rebooted
    # before a driver is loaded, never in the middle of a run.
    if ($proc.ExitCode -ne 0 -and $proc.ExitCode -ne 3010) {
        throw "$what installer failed with exit $($proc.ExitCode)"
    }
}

try {
    if (-not (Test-Path $msbuild)) {
        $vsInstaller = Join-Path $env:TEMP 'vs_BuildTools.exe'
        Save-File 'https://aka.ms/vs/17/release/vs_BuildTools.exe' $vsInstaller
        # Only the C++ build tools: a driver project needs MSBuild and the VC
        # toolset, not the IDE. The SDK is installed separately below so its
        # build number is explicit and matches the WDK.
        Invoke-Installer $vsInstaller @(
            '--quiet', '--wait', '--norestart', '--nocache',
            '--installPath', 'C:\BuildTools',
            '--add', 'Microsoft.VisualStudio.Workload.VCTools',
            '--add', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64',
            '--add', 'Component.Microsoft.Windows.DriverKit.BuildTools',
            '--add', 'Microsoft.VisualStudio.Component.VC.Runtimes.x86.x64.Spectre'
        ) 'Visual Studio Build Tools'
    } else {
        Write-Step "Build Tools already present ($msbuild)"
    }

    # Check the two driver-only components separately from the initial install:
    # an older install (or a partial one) may lack them, and the WDK setup only
    # registers its MSBuild toolset when the "Windows Driver Kit" Visual Studio
    # component is already present, which Build Tools does not offer (B-038).
    # The driver projects also build with Spectre mitigation, which needs the
    # matching runtime libraries (B-039).
    $missing = @()
    if (-not (Test-Path $toolset)) {
        $missing += 'Component.Microsoft.Windows.DriverKit.BuildTools'
    }
    $vcTools = Get-ChildItem 'C:\BuildTools\VC\Tools\MSVC' -Directory -ErrorAction SilentlyContinue |
        Sort-Object Name | Select-Object -Last 1
    if (-not $vcTools -or -not (Test-Path (Join-Path $vcTools.FullName 'lib\spectre\x64'))) {
        $missing += 'Microsoft.VisualStudio.Component.VC.Runtimes.x86.x64.Spectre'
    }
    if ($missing.Count -gt 0) {
        $modify = @('modify', '--installPath', 'C:\BuildTools', '--quiet', '--norestart')
        foreach ($id in $missing) { $modify += @('--add', $id) }
        Invoke-Installer $vsSetup $modify 'Build Tools driver components'
    }

    if (-not (Test-Path (Join-Path $kits "Include\$sdkVersion\um\Windows.h"))) {
        $sdkInstaller = Join-Path $env:TEMP 'winsdksetup.exe'
        # 2338977 is the Windows 11 SDK 26100 download link from
        # https://learn.microsoft.com/windows-hardware/drivers/other-wdk-downloads
        Save-File 'https://go.microsoft.com/fwlink/?linkid=2338977' $sdkInstaller
        # Do not pass `/features OptionId.WindowsSoftwareDevelopmentKit`: the
        # 26100.6901 bundle no longer offers that feature and exits 1001
        # (B-036). The quiet default install includes the headers and tools.
        Invoke-Installer $sdkInstaller @(
            '/quiet', '/norestart', '/log', 'C:\sdk-install.log'
        ) 'Windows SDK 26100'
    } else {
        Write-Step "SDK $sdkVersion already present"
    }

    if (-not (Test-Path $iddcx)) {
        $wdkInstaller = Join-Path $env:TEMP 'wdksetup.exe'
        # 2335869 is the WDK 26100.6584 download link from the same page.
        Save-File 'https://go.microsoft.com/fwlink/?linkid=2335869' $wdkInstaller
        Invoke-Installer $wdkInstaller @('/quiet', '/norestart', '/log', 'C:\wdk-install.log') 'Windows Driver Kit 26100'
    } else {
        Write-Step "WDK (IddCx.h) already present"
    }

    if (-not (Test-Path $iddcx)) {
        throw "IddCx.h still missing after the WDK install; check C:\toolchain.log"
    }

    if (-not (Test-Path $toolset)) {
        throw "WindowsUserModeDriver10.0 toolset still missing; check C:\toolchain.log"
    }

    if (-not (Test-Path $rustup)) {
        Write-Step 'installing rustup'
        & winget install --id Rustlang.Rustup -e --silent `
            --accept-package-agreements --accept-source-agreements --disable-interactivity
        if ($LASTEXITCODE -ne 0) { throw "rustup install failed (exit $LASTEXITCODE)" }
    } else {
        Write-Step 'rustup already present'
    }
    if (-not (Test-Path $rustup)) {
        throw "rustup not found at $rustup after installation"
    }
    Write-Step "installing Rust $rustChannel (MSVC)"
    & $rustup toolchain install $rustChannel --profile minimal
    if ($LASTEXITCODE -ne 0) { throw "Rust toolchain install failed (exit $LASTEXITCODE)" }
    & $rustup default $rustChannel
    if ($LASTEXITCODE -ne 0) { throw "could not select Rust $rustChannel (exit $LASTEXITCODE)" }

    $msbuildVersion = (& $msbuild -version -nologo | Select-Object -Last 1)
    $rustVersion = (& $rustc --version)
    @(
        'status=ok'
        "finished=$((Get-Date).ToUniversalTime().ToString('o'))"
        "msbuild=$msbuildVersion"
        "sdk=$sdkVersion"
        "iddcx=$iddcx"
        "toolset=$toolset"
        "wdk_root=$kits"
        "rust=$rustVersion"
    ) | Set-Content -Path 'C:\toolchain-done.txt' -Encoding ascii

    Write-Step 'done'
    Stop-Transcript | Out-Null
    exit 0
} catch {
    Write-Host "TOOLCHAIN FAILED: $($_.Exception.Message)"
    "failed=$((Get-Date).ToUniversalTime().ToString('o'))`nmessage=$($_.Exception.Message)`n$($_.ScriptStackTrace)" |
        Set-Content -Path 'C:\toolchain-failed.txt' -Encoding ascii
    Stop-Transcript | Out-Null
    exit 1
}
