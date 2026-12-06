#!/usr/bin/env bash
# One-command S7 measurement: hold an evdi output, mirror the laptop panel onto
# it, and compare kwin_wayland's CPU with the output on and off.
#
# Run it once on stock KWin and once after installing the patched libkwin and
# restarting the session (see packaging/kwin/README.md). measure-cpu.sh prints
# which libkwin the running compositor actually mapped, so the two runs cannot
# be confused, and it refuses to report if KWin did not apply the mirror.
#
# Usage: run.sh [seconds]
# Defaults: 30 seconds per window. Needs the evdi module loaded, cargo,
# kscreen-doctor and qml6. It leaves no evdi output behind.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)

[ -d /sys/module/evdi ] || {
    echo "error: evdi is not loaded; load the patched module first" >&2
    exit 1
}

exec bash "$here/measure-cpu.sh" "${1:-30}"
