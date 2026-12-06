#!/usr/bin/env bash
# One-command S7 measurement: hold an evdi output, wait for KWin to publish it,
# then measure kwin_wayland CPU with the full-screen workload.
#
# Run once before and once after installing the patched libkwin and restarting
# the session (see packaging/kwin/README.md). The measurement script prints
# whether the running KWin started before or after the override.
#
# Usage: run.sh [seconds]
# Defaults: 30 seconds. Needs the evdi module loaded, cargo, kscreen-doctor and
# qml6. It leaves no evdi output behind.
set -euo pipefail

seconds=${1:-30}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)

[ -d /sys/module/evdi ] || {
    echo "error: evdi is not loaded; load the patched module first" >&2
    exit 1
}

cleaned=$(mktemp)
trap 'kill "$holder" 2>/dev/null || true; wait "$holder" 2>/dev/null || true; rm -f "$cleaned"' EXIT

(
    cd "$repo"
    LD_LIBRARY_PATH="$repo/target/evdi-patched/library" \
        cargo run -q -p libretab-display --example evdi_capture -- 180
) >/tmp/libretab-s7-holder.log 2>&1 &
holder=$!

output=""
for _ in $(seq 1 30); do
    kscreen-doctor -o 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g' >"$cleaned" || true
    output=$(awk '/^Output: [0-9]+ / { name=$3; if (name ~ /^DVI-I-/) { print name; exit } }' "$cleaned")
    [ -n "$output" ] && break
    sleep 1
done
[ -n "$output" ] || {
    echo "error: KWin did not publish an evdi output; see /tmp/libretab-s7-holder.log" >&2
    exit 1
}

source_output=$(awk '/^Output: [0-9]+ / { name=$3; if (name != "'"$output"'") { print name; exit } }' "$cleaned")
source_output=${source_output:-eDP-1}

echo "evdi output: $output (source $source_output)"
bash "$here/measure-cpu.sh" "$seconds" "$output" "$source_output"
