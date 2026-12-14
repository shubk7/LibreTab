#!/usr/bin/env bash
# Build the Linux release bundle into dist/ (layout: docs/PLATFORMS.md).
#
# Only the pieces that exist today are included: the daemon, the CLI, the
# dashboard, the systemd user unit, the desktop entry, the input udev rule and
# the install/uninstall scripts.
set -euo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
cd "$repo"

version=$(awk -F'"' '/^\[workspace.package\]/ { in_block = 1 }
  in_block && /^version = "/ { print $2; exit }' Cargo.toml)
if [ -z "$version" ]; then
  echo "dist: could not read the workspace version from Cargo.toml" >&2
  exit 1
fi

target=$(rustc -vV | sed -n 's/^host: //p')
if [ -z "$target" ]; then
  echo "dist: could not determine the host target triple" >&2
  exit 1
fi

name="libretab-${version}-${target}"
stage="dist/${name}"
archive="dist/${name}.tar.gz"

echo "dist: building release binaries for ${target}"
cargo build --locked --release -p libretab-daemon -p libretab-cli -p libretab-gui

echo "dist: staging ${stage}"
rm -rf "$stage"
install -Dm755 target/release/libretabd "$stage/bin/libretabd"
install -Dm755 target/release/libretab "$stage/bin/libretab"
install -Dm755 target/release/libretab-gui "$stage/bin/libretab-gui"
install -Dm644 packaging/linux/libretab.service \
  "$stage/lib/systemd/user/libretab.service"
install -Dm644 packaging/linux/libretab.desktop \
  "$stage/share/applications/libretab.desktop"
install -Dm644 packaging/linux/libretab.svg \
  "$stage/share/icons/hicolor/scalable/apps/libretab.svg"
install -Dm644 packaging/linux/60-libretab.rules \
  "$stage/lib/udev/rules.d/60-libretab.rules"
install -Dm755 packaging/linux/install.sh "$stage/install.sh"
install -Dm755 packaging/linux/uninstall.sh "$stage/uninstall.sh"
install -Dm644 packaging/linux/README.md "$stage/README.md"
install -Dm644 LICENSE "$stage/LICENSE"

mkdir -p dist
tar -C dist -czf "$archive" "$name"

# Cheap self-check: a bundle that misses a binary or a script would still
# extract, so fail here instead of at the user's machine.
listing=$(tar -tzf "$archive")
for path in \
  bin/libretabd \
  bin/libretab \
  bin/libretab-gui \
  lib/systemd/user/libretab.service \
  share/applications/libretab.desktop \
  share/icons/hicolor/scalable/apps/libretab.svg \
  lib/udev/rules.d/60-libretab.rules \
  install.sh \
  uninstall.sh \
  README.md \
  LICENSE; do
  if ! grep -qx "${name}/${path}" <<<"$listing"; then
    echo "dist: ${path} is missing from ${archive}" >&2
    exit 1
  fi
done

# Run the entry points from inside the archive, not the build tree, so a wrong
# layout or a missing runtime library fails here instead of on a user machine.
smoke=$(mktemp -d)
trap 'rm -rf "$smoke"' EXIT
tar -xzf "$archive" -C "$smoke"
"$smoke/$name/bin/libretab" --help >/dev/null
"$smoke/$name/bin/libretab-gui" --help >/dev/null
"$smoke/$name/install.sh" --help >/dev/null
"$smoke/$name/uninstall.sh" --help >/dev/null

echo "dist: wrote ${archive}"
