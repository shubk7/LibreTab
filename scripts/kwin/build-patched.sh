#!/usr/bin/env bash
# Build a KWin with the display-only platform GPU fix from packaging/kwin/.
#
# The fix lets KWin pair evdi (a DRM_BUS_PLATFORM display device with no render
# node) with a hardware render device instead of its udmabuf/llvmpipe software
# device. See packaging/kwin/README.md and ADR-0030.
#
# This only builds; it never installs or asks for root. The result lands in
# target/kwin-patched/install/bin/kwin_wayland. Point a user systemd override
# at that binary, or install it system-wide yourself. The installed binary has
# an RPATH to its own lib directory; do not try to patch the distribution
# kwin_wayland with LD_LIBRARY_PATH, because its cap_sys_nice makes the loader
# ignore that variable (see packaging/kwin/README.md).
#
# Usage: scripts/kwin/build-patched.sh [source-dir]
#
# source-dir defaults to a shallow clone of KWin v6.8.3 in target/kwin-src.
# Building KWin needs cmake, ninja and the distribution's KWin development
# packages (Qt 6, KF6, extra-cmake-modules, plasma-wayland-protocols,
# wayland-protocols, Mesa/EGL, libdrm, libinput, Wayland).
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/../.." && pwd)
version=v6.8.3
patch_file="$repo_root/packaging/kwin/0001-render-platform-display-devices-on-a-gpu.patch"
src=${1:-"$repo_root/target/kwin-src"}
build="$repo_root/target/kwin-patched"

for tool in git cmake ninja; do
    command -v "$tool" >/dev/null || {
        echo "error: $tool is required to build KWin" >&2
        exit 1
    }
done

[ -f "$patch_file" ] || {
    echo "error: missing $patch_file" >&2
    exit 1
}

if [ ! -d "$src/.git" ]; then
    echo "kwin: cloning $version into $src"
    git clone --depth 1 --branch "$version" \
        https://invent.kde.org/plasma/kwin.git "$src"
fi

if git -C "$src" apply --reverse --check "$patch_file" >/dev/null 2>&1; then
    echo "kwin: patch already applied"
elif git -C "$src" apply --check "$patch_file" >/dev/null 2>&1; then
    git -C "$src" apply "$patch_file"
    echo "kwin: applied $(basename "$patch_file")"
else
    echo "error: $patch_file does not apply to $src" >&2
    echo "error: use a clean KWin $version checkout" >&2
    exit 1
fi

cmake -S "$src" -B "$build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release \
    -DCMAKE_INSTALL_PREFIX="$build/install" \
    -DBUILD_TESTING=OFF
cmake --build "$build"
cmake --install "$build"

echo "kwin: built $build/install/bin/kwin_wayland"
