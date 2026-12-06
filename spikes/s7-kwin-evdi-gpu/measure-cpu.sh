#!/usr/bin/env bash
# Measure kwin_wayland CPU with an evdi output mirrored from the laptop panel.
#
# This is the end-to-end check for spike S7 (ADR-0030): the stock compositor
# renders the evdi output with llvmpipe, the patched one on the internal GPU.
# Run it once with the distro KWin and once after restarting the session with
# the patched libkwin (see README.md). It prints which libkwin the running
# compositor actually loaded, so the two runs cannot be confused.
#
# Usage: measure-cpu.sh [seconds] [evdi-output] [source-output]
# Defaults: 30 seconds, DVI-I-1 mirrored from eDP-1.
#
# Needs the evdi module loaded (`sudo insmod ... initial_device_count=1`) and
# `kscreen-doctor`, `qml6` and `getconf`. It mirrors the panel onto the evdi
# output, runs a full-screen animation for the measurement and then disables
# the evdi output again.
set -euo pipefail

duration=${1:-30}
evdi_output=${2:-DVI-I-1}
source_output=${3:-eDP-1}
here=$(cd "$(dirname "$0")" && pwd)

[ -d /sys/module/evdi ] || {
    echo "error: evdi is not loaded; load the patched module first" >&2
    exit 1
}
for tool in kscreen-doctor qml6 getconf pgrep; do
    command -v "$tool" >/dev/null || {
        echo "error: $tool is required" >&2
        exit 1
    }
done

pid=$(pgrep -x kwin_wayland | head -1)
[ -n "$pid" ] || {
    echo "error: kwin_wayland is not running" >&2
    exit 1
}

# KWin sets itself non-dumpable, so /proc/<pid>/maps is root-only and the
# loaded library cannot be inspected. Compare the compositor's start time with
# the override's mtime instead: if KWin started before the override existed,
# the running process still has the distro libkwin.
override="$HOME/.config/systemd/user/plasma-kwin_wayland.service.d/10-libretab-kwin-patch.conf"
if [ -f "$override" ]; then
    override_mtime=$(stat -c %Y "$override")
    hz=$(getconf CLK_TCK)
    btime=$(awk '/^btime/ {print $2}' /proc/stat)
    start_ticks=$(awk '{print $22}' "/proc/$pid/stat")
    kwin_start=$((btime + start_ticks / hz))
    if [ "$kwin_start" -gt "$override_mtime" ]; then
        lib="patched (KWin started after the override was installed)"
    else
        lib="distro (KWin started before the override; restart the session)"
    fi
else
    lib="distro (no LibreTab override)"
fi

cleanup() {
    kill "$workload" 2>/dev/null || true
    wait "$workload" 2>/dev/null || true
    kscreen-doctor "output.$evdi_output.disable" >/dev/null 2>&1 || true
}
trap cleanup EXIT

echo "kwin_wayland pid: $pid"
echo "libkwin loaded:   $lib"
echo "output:           $evdi_output mirrored from $source_output"

kscreen-doctor \
    "output.$evdi_output.enable" \
    "output.$evdi_output.mode.2000x1200@60" \
    "output.$evdi_output.mirror.$source_output" >/dev/null

qml6 "$here/spin.qml" >/dev/null 2>&1 &
workload=$!
sleep 3

hz=$(getconf CLK_TCK)
t0=$(awk '{print $14+$15}' "/proc/$pid/stat")
sleep "$duration"
t1=$(awk '{print $14+$15}' "/proc/$pid/stat")

awk -v a="$t0" -v b="$t1" -v hz="$hz" -v d="$duration" \
    'BEGIN { printf "kwin_wayland CPU: %.1f%% of one core over %ss\n", (b-a)/hz/d*100, d }'
