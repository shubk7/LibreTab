# Build the Windows release bundle into dist/ (layout: docs/PLATFORMS.md).
#
# Runs on Windows with the WDK toolchain installed (`just vm-toolchain win11`).
# The driver is test-signed here; install.ps1 trusts the exported certificate
# on the target machine. Only the pieces that exist today are included: the
# daemon, CLI, dashboard, privileged display helper, the driver package,
# install/uninstall scripts and a README.
#
# Usage: dist.ps1 [-OutDir DIR] [-DriverProject PATH] [-SkipDriverBuild] [-NoFfmpeg]

param(
    [string]$OutDir,
    [string]$DriverProject,
    [switch]$SkipDriverBuild,
    [switch]$NoFfmpeg
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
if (-not $OutDir) { $OutDir = Join-Path $repo 'dist' }
New-Item -ItemType Directory -Force $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path
if (-not $DriverProject) {
    $DriverProject = Join-Path $repo 'driver\windows\LibreTabIdd.vcxproj'
}

function Write-Step([string]$message) {
    Write-Host "==> $message"
}

# Workspace version, the same field scripts/dist.sh reads on Linux.
$cargoToml = Get-Content (Join-Path $repo 'Cargo.toml') -Raw
if ($cargoToml -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw 'could not read the workspace version from Cargo.toml'
}
$version = $Matches[1]

$triple = (& rustc -vV) | Where-Object { $_ -like 'host:*' } |
    ForEach-Object { $_.Substring(5).Trim() }
if ($triple -notlike 'x86_64-pc-windows-*') {
    throw "the Windows bundle must be built on Windows, got host $triple"
}

$name = "libretab-$version-$triple"
$stage = Join-Path $OutDir $name
$archive = Join-Path $OutDir "$name.zip"

Write-Step "building release binaries for $triple"
Set-Location $repo
$cargoArgs = @(
    'build', '--locked', '--release',
    '-p', 'libretab-daemon',
    '-p', 'libretab-cli',
    '-p', 'libretab-gui',
    '-p', 'libretab-display-host'
)
if ($NoFfmpeg) {
    # Packaging-only builds (the VM harness) have no FFmpeg development
    # headers. A shipping bundle must include the encoder backend.
    $cargoArgs += '--no-default-features'
}
& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) { throw "cargo build failed (exit $LASTEXITCODE)" }

$driverPackage = Join-Path (Split-Path -Parent $DriverProject) 'x64\Release\LibreTabIdd'
if (-not $SkipDriverBuild) {
    Write-Step 'building the IddCx driver'
    & (Join-Path $PSScriptRoot 'build-driver.ps1') -Project $DriverProject
    if ($LASTEXITCODE -ne 0) { throw 'driver build failed' }
}

Write-Step 'test-signing the driver package'
# -SignOnly also regenerates the catalog, which signing the DLL invalidates.
& (Join-Path $PSScriptRoot 'install-driver.ps1') -Package $driverPackage -SignOnly
if ($LASTEXITCODE -ne 0) { throw 'driver signing failed' }
$cert = Join-Path $env:TEMP 'libretab-test.cer'
if (-not (Test-Path $cert)) { throw "the signing step did not export $cert" }

Write-Step "staging $stage"
if (Test-Path $stage) { Remove-Item $stage -Recurse -Force }
foreach ($dir in @('bin', 'driver')) {
    New-Item -ItemType Directory -Force (Join-Path $stage $dir) | Out-Null
}

foreach ($exe in @('libretabd.exe', 'libretab.exe', 'libretab-gui.exe', 'libretab-display-host.exe')) {
    $source = Join-Path $repo "target\release\$exe"
    if (-not (Test-Path $source)) { throw "missing build output $source" }
    Copy-Item $source (Join-Path $stage "bin\$exe")
}

if (-not $NoFfmpeg) {
    # The encoder links FFmpeg dynamically (ffmpeg-sys-next finds the headers
    # and import libraries through FFMPEG_DIR). The target machine has no
    # FFmpeg on PATH, so the bundle must carry the runtime DLLs next to the
    # executables or libretabd will not even start.
    $ffmpegBin = if ($env:FFMPEG_DIR) { Join-Path $env:FFMPEG_DIR 'bin' } else { $null }
    if (-not $ffmpegBin -or -not (Test-Path $ffmpegBin)) {
        throw 'the encoder is enabled but FFMPEG_DIR does not point at an FFmpeg build with a bin\ directory. Set FFMPEG_DIR (include\, lib\, bin\) or pass -NoFfmpeg for a packaging-only build'
    }
    $dlls = @(Get-ChildItem (Join-Path $ffmpegBin '*.dll') -ErrorAction SilentlyContinue)
    if ($dlls.Count -eq 0) {
        throw "no FFmpeg DLLs in $ffmpegBin; a bundle with the encoder must ship them"
    }
    foreach ($dll in $dlls) {
        Copy-Item $dll.FullName (Join-Path $stage "bin\$($dll.Name)")
    }
    Write-Step "bundling $($dlls.Count) FFmpeg runtime DLLs from $ffmpegBin"

    # Shipping the DLLs redistributes FFmpeg, so carry its licence and a
    # pointer to the corresponding sources in the archive itself.
    $ffmpegLicense = Join-Path $env:FFMPEG_DIR 'LICENSE.txt'
    if (Test-Path $ffmpegLicense) {
        Copy-Item $ffmpegLicense (Join-Path $stage 'FFMPEG-LICENSE.txt')
    }
    @'
This bundle's av*.dll and sw*.dll files are FFmpeg, built from the package in
FFMPEG_DIR when the bundle was produced. FFmpeg is GPLv3, like LibreTab.

FFmpeg: https://ffmpeg.org/ and https://ffmpeg.org/download.html

The CI-built bundle uses the BtbN/FFmpeg-Builds n9.1 shared package:
https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest/ffmpeg-n9.1-latest-win64-gpl-shared-9.1.zip
That package and the project's build scripts identify the exact binaries and
the corresponding FFmpeg source revision. Offer the same sources when you
publish a bundle built from a different FFmpeg package.
'@ | Set-Content -Path (Join-Path $stage 'FFMPEG-SOURCE.txt') -Encoding utf8
}

foreach ($file in @('LibreTabIdd.dll', 'LibreTabIdd.inf', 'LibreTabIdd.cat')) {
    $source = Join-Path $driverPackage $file
    if (-not (Test-Path $source)) { throw "missing driver file $source" }
    Copy-Item $source (Join-Path $stage "driver\$file")
}
Copy-Item $cert (Join-Path $stage 'driver\LibreTabIdd.cer')

foreach ($file in @('install.ps1', 'uninstall.ps1', 'README.md')) {
    Copy-Item (Join-Path $repo "packaging\windows\$file") (Join-Path $stage $file)
}
Copy-Item (Join-Path $repo 'LICENSE') (Join-Path $stage 'LICENSE')

Write-Step "writing $archive"
Remove-Item $archive -Force -ErrorAction SilentlyContinue
# Windows' bsdtar writes a conforming archive (forward slashes); Windows
# PowerShell's Compress-Archive uses backslashes, which other unzip tools
# misread. Fall back only where tar is unavailable (pre-1803 Windows).
if (Get-Command tar.exe -ErrorAction SilentlyContinue) {
    & tar.exe -a -c -f $archive -C $OutDir $name
    if ($LASTEXITCODE -ne 0) { throw "tar failed to write $archive (exit $LASTEXITCODE)" }
} else {
    Compress-Archive -Path $stage -DestinationPath $archive -CompressionLevel Optimal -Force
}
if (-not (Test-Path $archive)) { throw "no archive was written at $archive" }

# Cheap self-check: a bundle that misses a binary or a script would still
# extract, so fail here instead of on the user's machine.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [System.IO.Compression.ZipFile]::OpenRead($archive)
try {
    $entries = @($zip.Entries | ForEach-Object { $_.FullName } | Where-Object { $_ -notmatch '/$' } |
        ForEach-Object { $_ -replace '\\', '/' -replace '^[^/]+/', '' })
    $expected = @(
        'bin/libretabd.exe',
        'bin/libretab.exe',
        'bin/libretab-gui.exe',
        'bin/libretab-display-host.exe',
        'driver/LibreTabIdd.dll',
        'driver/LibreTabIdd.inf',
        'driver/LibreTabIdd.cat',
        'driver/LibreTabIdd.cer',
        'install.ps1',
        'uninstall.ps1',
        'README.md',
        'LICENSE'
    )
    foreach ($path in $expected) {
        if ($entries -notcontains $path) {
            throw "$path is missing from $archive (entries: $($entries -join ', '))"
        }
    }
    if (-not $NoFfmpeg -and -not ($entries | Where-Object { $_ -like 'bin/avcodec-*.dll' })) {
        throw 'the bundle was built with the encoder but has no FFmpeg avcodec DLL in bin\'
    }
} finally {
    $zip.Dispose()
}

# The scripts are the only thing a user runs; make sure they parse.
foreach ($script in @('install.ps1', 'uninstall.ps1')) {
    $tokens = $null
    $errors = $null
    [System.Management.Automation.Language.Parser]::ParseFile(
        (Join-Path $stage $script), [ref]$tokens, [ref]$errors) | Out-Null
    if ($errors.Count -ne 0) {
        throw "$script has PowerShell syntax errors: $($errors[0].Message)"
    }
}

Write-Host "dist: wrote $archive"
