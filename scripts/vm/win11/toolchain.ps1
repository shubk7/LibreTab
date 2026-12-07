# Install the Windows driver toolchain in the persistent dev VM.
#
# Run by scripts/vm/toolchain.sh over SSH. Installs Visual Studio 2022 Build
# Tools (C++ workload), the Windows 11 SDK and the matching WDK, then writes
# C:\toolchain-done.txt. Idempotent: each step is skipped when its output
# already exists, so a re-run only fills gaps.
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
$iddcx = Join-Path $kits "Include\$sdkVersion\um\IddCx.h"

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
            '--add', 'Microsoft.VisualStudio.Component.VC.Tools.x86.x64'
        ) 'Visual Studio Build Tools'
    } else {
        Write-Step "Build Tools already present ($msbuild)"
    }

    if (-not (Test-Path (Join-Path $kits "Include\$sdkVersion\um\Windows.h"))) {
        $sdkInstaller = Join-Path $env:TEMP 'winsdksetup.exe'
        # 2338977 is the Windows 11 SDK 26100.6584 download link from
        # https://learn.microsoft.com/windows-hardware/drivers/other-wdk-downloads
        Save-File 'https://go.microsoft.com/fwlink/?linkid=2338977' $sdkInstaller
        Invoke-Installer $sdkInstaller @(
            '/features', 'OptionId.WindowsSoftwareDevelopmentKit', '/quiet', '/norestart'
        ) 'Windows SDK 26100'
    } else {
        Write-Step "SDK $sdkVersion already present"
    }

    if (-not (Test-Path $iddcx)) {
        $wdkInstaller = Join-Path $env:TEMP 'wdksetup.exe'
        # 2335869 is the WDK 26100.6584 download link from the same page.
        Save-File 'https://go.microsoft.com/fwlink/?linkid=2335869' $wdkInstaller
        Invoke-Installer $wdkInstaller @('/quiet', '/norestart') 'Windows Driver Kit 26100'
    } else {
        Write-Step "WDK (IddCx.h) already present"
    }

    if (-not (Test-Path $iddcx)) {
        throw "IddCx.h still missing after the WDK install; check C:\toolchain.log"
    }

    $msbuildVersion = (& $msbuild -version -nologo | Select-Object -Last 1)
    @(
        'status=ok'
        "finished=$((Get-Date).ToUniversalTime().ToString('o'))"
        "msbuild=$msbuildVersion"
        "sdk=$sdkVersion"
        "iddcx=$iddcx"
        "wdk_root=$kits"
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
