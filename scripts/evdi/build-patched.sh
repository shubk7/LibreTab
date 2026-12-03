#!/usr/bin/env bash
# Build a patched evdi module and libevdi that complete the pageflip at commit.
#
# Stock evdi defers the pageflip until the client copies the framebuffer, which
# adds the copy to every frame interval and caps a 60 Hz KWin output at ~50 fps.
# See packaging/evdi/README.md and ADR-0027.
#
# Usage: scripts/evdi/build-patched.sh [source-dir]
#
# source-dir defaults to a shallow clone of evdi v1.15.1 in target/evdi-src.
# The patched build lands in target/evdi-patched. This script only builds; it
# never loads the module or asks for root.
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/../.." && pwd)
version=v1.15.1
patch_file="$repo_root/packaging/evdi/0001-pageflip-at-commit.patch"
src=${1:-"$repo_root/target/evdi-src"}
build="$repo_root/target/evdi-patched"

[ -f "$patch_file" ] || {
    echo "error: missing $patch_file" >&2
    exit 1
}

if [ ! -d "$src/module" ]; then
    echo "evdi source not found at $src; cloning $version"
    git clone --depth 1 --branch "$version" \
        https://github.com/DisplayLink/evdi.git "$src"
fi

if [ -d "$src/.git" ] && [ -n "$(git -C "$src" status --porcelain)" ]; then
    echo "error: $src has local changes; use a clean evdi checkout" >&2
    exit 1
fi

if ! git -C "$src" rev-parse --verify --quiet "$version^{commit}" >/dev/null; then
    echo "error: $src does not contain the $version tag" >&2
    exit 1
fi

rm -rf "$build"
mkdir -p "$build"
git -C "$src" archive "$version" | tar -x -C "$build"

patch -d "$build" -p1 < "$patch_file"

# CachyOS kernels are clang-built, so GCC cannot parse the kernel's -mllvm
# flags: use LLVM=1. The module's -Wextra also trips on kernel headers, so
# override FLAGS_C to drop -Werror there (the same flags docs/DEVELOPMENT.md
# documents for the stock module).
make -C "$build" LLVM=1 CC=clang \
    FLAGS_C="-Wall -Wextra -Wno-error=missing-field-initializers -Wno-unused-parameter" \
    module library

echo
echo "module:  $build/module/evdi.ko"
echo "libevdi: $build/library/libevdi.so.1.15.1"
echo
echo "Load it (needs root):"
echo "  sudo insmod $build/module/evdi.ko initial_device_count=1"
echo "Run the daemon against the patched library:"
echo "  LD_LIBRARY_PATH=$build/library libretab daemon --display evdi"
