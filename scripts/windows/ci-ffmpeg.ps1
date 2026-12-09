# Install the FFmpeg build and libclang that the Windows encoder needs.
#
# ffmpeg-next 9.1 is built from FFmpeg's headers through bindgen (libclang),
# and ffmpeg-sys-next finds them through FFMPEG_DIR. The version is pinned to
# n9.1, the same FFmpeg the Linux host builds against: BtbN's `master` package
# already carries codec IDs that ffmpeg-next 9.1 does not match exhaustively
# (E0004 `AV_CODEC_ID_PCM_PAMF` in src/codec/id.rs), so do not "upgrade" to it.
#
# The shared package is used because it ships include/, the MSVC import
# libraries and the runtime DLLs together; dist.ps1 copies those DLLs into the
# bundle so libretabd starts on a machine without FFmpeg.
#
# Usage: pwsh scripts/windows/ci-ffmpeg.ps1 [-Destination C:\ffmpeg]
# Exports FFMPEG_DIR and LIBCLANG_PATH (also into $GITHUB_ENV on CI).

param(
    [string]$Destination = 'C:\ffmpeg'
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

# The n9.1 shared build from BtbN/FFmpeg-Builds (GPLv3, same as LibreTab; see
# "FFmpeg in this bundle" in packaging/windows/README.md before publishing).
$ffmpegUrl = 'https://github.com/FFmpeg-Builds/FFmpeg-Builds/releases/download/latest/ffmpeg-n9.1-latest-win64-gpl-shared-9.1.zip'
# GitHub's Windows images ship LLVM here; bindgen only needs libclang.dll.
$libclang = 'C:\Program Files\LLVM\bin'

function Write-Step([string]$text) {
    Write-Host "==> $text"
}

if (-not (Test-Path (Join-Path $Destination 'include\libavcodec\avcodec.h'))) {
    Write-Step "downloading $ffmpegUrl"
    $zip = Join-Path $env:TEMP 'libretab-ffmpeg.zip'
    $unpack = Join-Path $env:TEMP 'libretab-ffmpeg-unpack'
    Invoke-WebRequest -Uri $ffmpegUrl -OutFile $zip -UseBasicParsing
    Remove-Item $unpack -Recurse -Force -ErrorAction SilentlyContinue
    Expand-Archive -LiteralPath $zip -DestinationPath $unpack -Force
    $root = Get-ChildItem $unpack -Directory | Select-Object -First 1
    if (-not $root) { throw "the FFmpeg archive had no top-level directory" }
    Remove-Item $Destination -Recurse -Force -ErrorAction SilentlyContinue
    Move-Item $root.FullName $Destination
    Remove-Item $unpack, $zip -Recurse -Force -ErrorAction SilentlyContinue
} else {
    Write-Step "FFmpeg already present at $Destination"
}

if (-not (Test-Path (Join-Path $libclang 'libclang.dll'))) {
    Write-Step 'installing LLVM (libclang for bindgen)'
    & winget install --id LLVM.LLVM -e --silent `
        --accept-package-agreements --accept-source-agreements --disable-interactivity
    if ($LASTEXITCODE -ne 0) { throw "LLVM install failed (exit $LASTEXITCODE)" }
}
if (-not (Test-Path (Join-Path $libclang 'libclang.dll'))) {
    throw "libclang.dll not found at $libclang"
}

# Subsequent steps in the same job read these from the environment.
$env:FFMPEG_DIR = $Destination
$env:LIBCLANG_PATH = $libclang
if ($env:GITHUB_ENV) {
    "FFMPEG_DIR=$Destination" | Out-File -FilePath $env:GITHUB_ENV -Append -Encoding utf8
    "LIBCLANG_PATH=$libclang" | Out-File -FilePath $env:GITHUB_ENV -Append -Encoding utf8
}
if ($env:GITHUB_PATH) {
    $libclang | Out-File -FilePath $env:GITHUB_PATH -Append -Encoding utf8
    # Test binaries and libretabd need the FFmpeg DLLs on PATH.
    Join-Path $Destination 'bin' | Out-File -FilePath $env:GITHUB_PATH -Append -Encoding utf8
}

Write-Step "FFMPEG_DIR=$Destination"
Write-Step "LIBCLANG_PATH=$libclang"
Get-ChildItem (Join-Path $Destination 'bin') -Filter '*.dll' |
    ForEach-Object { Write-Step "  runtime $($_.Name)" }
