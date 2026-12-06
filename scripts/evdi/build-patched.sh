#!/usr/bin/env bash
# Build an evdi module and libevdi from the vendored v1.15.1 source.
#
# With --stock this builds the unmodified upstream module into
# target/evdi-stock, the baseline for the capture-rate comparison in
# docs/bench/2026-12-03-evdi-capture-rate.md. Without it, the required pageflip-at-
# commit patch is applied and the build lands in target/evdi-patched; stock
# evdi defers the pageflip until the client copies the framebuffer, which
# adds the copy to every frame interval and caps a 60 Hz KWin output at
# ~50 fps. See packaging/evdi/README.md and ADR-0027.
#
# Usage: scripts/evdi/build-patched.sh [--stock] [source-dir]
#
# source-dir defaults to a shallow clone of evdi v1.15.1 in target/evdi-src.
# This script only builds; it never loads the module or asks for root.
set -euo pipefail

repo_root=$(cd "$(dirname "$0")/../.." && pwd)
version=v1.15.1
patch_file="$repo_root/packaging/evdi/0001-pageflip-at-commit.patch"

stock=false
if [ "${1:-}" = "--stock" ]; then
    stock=true
    shift
fi
src=${1:-"$repo_root/target/evdi-src"}
if $stock; then
    build="$repo_root/target/evdi-stock"
else
    build="$repo_root/target/evdi-patched"
    [ -f "$patch_file" ] || {
        echo "error: missing $patch_file" >&2
        exit 1
    }
fi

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

if $stock; then
    echo "building stock evdi (no patch)"
else
    patch -d "$build" -p1 < "$patch_file"
fi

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

# The module only loads into a running kernel of the release it was built
# against. Arch-style rolling updates ship a new kernel and headers together,
# so an older build dies with "Invalid module format" and a build on an
# updated-but-not-yet-rebooted system will not load either.
built=$(modinfo "$build/module/evdi.ko" 2>/dev/null | awk '/^vermagic:/ {print $2}')
running=$(uname -r)
if [ -n "$built" ] && [ "$built" != "$running" ]; then
    echo
    echo "WARNING: the module targets kernel $built but the running kernel is $running."
    echo "insmod will fail with 'Invalid module format' until you boot $built,"
    echo "or the kernel headers are updated to $running and this script is re-run."
fi

echo
echo "Load it (needs root):"
echo "  sudo insmod $build/module/evdi.ko initial_device_count=1"
echo "Run the daemon against this build's library:"
echo "  LD_LIBRARY_PATH=$build/library libretab daemon --display evdi"
