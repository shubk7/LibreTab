#!/usr/bin/env bash
# Install LibreTab from a release bundle.
#
# Copies files only: it never runs systemctl, never asks for sudo and never
# touches an existing trust store. Prints the commands needed to enable the
# user service and to install the input udev rule.
set -euo pipefail

prefix="${HOME}/.local"

usage() {
  cat <<'EOF'
Usage: ./install.sh [--prefix DIR]

  --prefix DIR   install under DIR (default: ~/.local)
                 use --prefix /usr/local together with sudo for a system-wide
                 install
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix)
      [ $# -ge 2 ] || { echo "install: --prefix needs a directory" >&2; exit 2; }
      prefix="$2"
      shift 2
      ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      echo "install: unknown argument $1" >&2
      usage >&2
      exit 2
      ;;
  esac
done

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
if [ ! -x "$here/bin/libretabd" ] || [ ! -x "$here/bin/libretab" ] \
  || [ ! -x "$here/bin/libretab-gui" ]; then
  echo "install: bin/libretabd, bin/libretab and bin/libretab-gui not found" >&2
  echo "install: extract the bundle first and run ./install.sh from its root" >&2
  exit 1
fi

bindir="$prefix/bin"
unitdir="$prefix/lib/systemd/user"
docdir="$prefix/share/doc/libretab"
appdir="$prefix/share/applications"
icondir="$prefix/share/icons/hicolor/scalable/apps"
rules_src="$here/lib/udev/rules.d/60-libretab.rules"
rules_dir="/etc/udev/rules.d"

for dir in "$bindir" "$unitdir" "$docdir" "$appdir" "$icondir"; do
  if ! mkdir -p "$dir" 2>/dev/null || [ ! -w "$dir" ]; then
    echo "install: cannot write to $dir" >&2
    echo "install: choose another --prefix or re-run with sudo for /usr/local" >&2
    exit 1
  fi
done

install -m755 "$here/bin/libretabd" "$bindir/libretabd"
install -m755 "$here/bin/libretab" "$bindir/libretab"
install -m755 "$here/bin/libretab-gui" "$bindir/libretab-gui"
install -m644 "$here/lib/systemd/user/libretab.service" "$unitdir/libretab.service"
install -m644 "$here/share/applications/libretab.desktop" "$appdir/libretab.desktop"
install -m644 "$here/share/icons/hicolor/scalable/apps/libretab.svg" \
  "$icondir/libretab.svg"

# Escape sed replacement metacharacters so a path is taken literally.
escaped=$(printf '%s' "$prefix" | sed 's/[&|\\]/\\&/g')

# The unit ships with the default prefix; point it at the chosen one.
sed -i "s|^ExecStart=%h/.local/bin/libretabd|ExecStart=${escaped}/bin/libretabd|" \
  "$unitdir/libretab.service"

# Desktop entry: absolute path, so a menu launch works even when the prefix's
# bin directory is not on PATH.
sed -i "s|@PREFIX@|${escaped}|g" "$appdir/libretab.desktop"

# A system-wide install already runs as root, so it can also place the rule.
# A per-user install must not silently use sudo; it prints the command below.
if [ "$prefix" = "/usr/local" ] && [ -f "$rules_src" ]; then
  install -m644 "$rules_src" "$rules_dir/60-libretab.rules"
  udevadm control --reload 2>/dev/null || true
  udevadm trigger --subsystem-match=misc 2>/dev/null || true
  echo "Installed the input udev rule in $rules_dir"
fi

install -m644 "$here/README.md" "$docdir/README.md"
install -m644 "$here/LICENSE" "$docdir/LICENSE"

cat <<EOF
Installed LibreTab into $prefix

  daemon:    $bindir/libretabd
  CLI:       $bindir/libretab
  dashboard: $bindir/libretab-gui

Enable the background daemon (optional):
  systemctl --user daemon-reload
  systemctl --user enable --now libretab.service

The unit starts \`libretabd --display evdi\`. evdi itself is not bundled:
install it from your distribution (DKMS) and run \`libretab doctor\` to check
the host before pairing a tablet.

Touch and pen input need write access to /dev/uinput. Install the bundled
udev rule once (it grants the seat user access, no root daemon):
  sudo install -m644 "$rules_src" "$rules_dir/60-libretab.rules"
  sudo udevadm control --reload && sudo udevadm trigger --subsystem-match=misc
EOF
