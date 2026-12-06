#!/usr/bin/env bash
# Checks that the tools the project needs are installed. Prints install hints (CachyOS/Arch).
# Exit code 0 even if optional tools are missing; non-zero only if a REQUIRED tool is missing.
set -uo pipefail

missing_required=0

check() { # name, required|optional, hint
  local name="$1" level="$2" hint="$3"
  if command -v "$name" >/dev/null 2>&1; then
    printf '  ok       %-14s %s\n' "$name" "$("$name" --version 2>/dev/null | head -n1)"
  else
    printf '  MISSING  %-14s (%s) -> %s\n' "$name" "$level" "$hint"
    [ "$level" = required ] && missing_required=1
  fi
}

echo "Required:"
check git     required "sudo pacman -S git"
check just    required "sudo pacman -S just"
check gh      required "sudo pacman -S github-cli, then: gh auth login"
check rustup  required "sudo pacman -S rustup && rustup default stable"
check cargo   required "rustup default stable"
check ffmpeg  required "sudo pacman -S ffmpeg"

echo "Recommended:"
# The encoder crate's FFmpeg backend is built by `just lint`/`just test-encode`.
if pkg-config --exists libavcodec 2>/dev/null; then
  printf '  ok       %-14s %s\n' "ffmpeg-dev" "$(pkg-config --modversion libavcodec)"
else
  printf '  MISSING  %-14s (%s) -> %s\n' "ffmpeg-dev" "optional" "sudo pacman -S ffmpeg (development headers)"
fi
# Slint's femtovg renderer links fontconfig when it builds the dashboard.
if pkg-config --exists fontconfig 2>/dev/null; then
  printf '  ok       %-14s %s\n' "fontconfig" "$(pkg-config --modversion fontconfig)"
else
  printf '  MISSING  %-14s (%s) -> %s\n' "fontconfig" "optional" "sudo pacman -S fontconfig (needs fontconfig.pc to build libretab-gui)"
fi
check cargo-nextest optional "cargo install cargo-nextest --locked"
check cargo-deny    optional "cargo install cargo-deny --locked"
check cargo-audit   optional "cargo install cargo-audit --locked"
check cargo-fuzz    optional "cargo install cargo-fuzz --locked (plus: rustup toolchain install nightly)"
check cargo-ndk     optional "cargo install cargo-ndk --locked"
check adb           optional "sudo pacman -S android-tools"
check shellcheck    optional "sudo pacman -S shellcheck"
check vainfo        optional "sudo pacman -S libva-utils"

echo "VM harness (needed when VMs are first set up; see docs/TESTING.md):"
check virsh         optional "sudo pacman -S libvirt"
check virt-install  optional "sudo pacman -S virt-install"
check qemu-img      optional "sudo pacman -S qemu-desktop"
check swtpm         optional "sudo pacman -S swtpm"
check xorriso       optional "sudo pacman -S libisoburn (builds the answer ISO)"
check virt-host-validate optional "sudo pacman -S libvirt"

echo "evdi module build (just evdi-stock / just evdi-patch; see docs/DEVELOPMENT.md):"
check clang         optional "sudo pacman -S clang (CachyOS kernels are clang-built; GCC cannot parse their -mllvm flags)"
check make          optional "sudo pacman -S make"

echo
if command -v gh >/dev/null 2>&1; then
  if gh auth status >/dev/null 2>&1; then echo "gh: authenticated"; else echo "gh: NOT authenticated -> run: gh auth login"; fi
fi
exit "$missing_required"
