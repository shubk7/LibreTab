#!/usr/bin/env bash
# Remove LibreTab installed by install.sh from the same prefix.
#
# Keeps the trust store (host key and paired tablets) unless the user deletes
# it; removing a host key would silently unpair every tablet.
set -euo pipefail

prefix="${HOME}/.local"

usage() {
  cat <<'EOF'
Usage: ./uninstall.sh [--prefix DIR]

  --prefix DIR   prefix used at install time (default: ~/.local)
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix)
      [ $# -ge 2 ] || { echo "uninstall: --prefix needs a directory" >&2; exit 2; }
      prefix="$2"
      shift 2
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      echo "uninstall: unknown argument $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

bindir="$prefix/bin"
unitdir="$prefix/lib/systemd/user"
docdir="$prefix/share/doc/libretab"
appdir="$prefix/share/applications"
icondir="$prefix/share/icons/hicolor/scalable/apps"

for file in "$bindir/libretabd" "$bindir/libretab" "$bindir/libretab-gui" \
  "$unitdir/libretab.service" "$docdir/README.md" "$docdir/LICENSE" \
  "$appdir/libretab.desktop" "$icondir/libretab.svg"; do
  if [ -e "$file" ]; then
    rm -f "$file"
  fi
done

# Best effort: only remove directories that are now empty.
for dir in "$docdir" "$unitdir" "$appdir" "$icondir"; do
  rmdir "$dir" 2>/dev/null || true
done

rules="/etc/udev/rules.d/60-libretab.rules"
if [ "$prefix" = "/usr/local" ] && [ -e "$rules" ]; then
  rm -f "$rules"
  udevadm control --reload 2>/dev/null || true
  echo "Removed the input udev rule from /etc/udev/rules.d"
fi

data_dir="${XDG_DATA_HOME:-$HOME/.local/share}/libretab"
cat <<EOF
Removed LibreTab from $prefix

If the service was enabled:
  systemctl --user disable --now libretab.service
  systemctl --user daemon-reload

The trust store and paired tablets were kept in:
  $data_dir
Delete that directory only if you also want to forget every pairing.
EOF
