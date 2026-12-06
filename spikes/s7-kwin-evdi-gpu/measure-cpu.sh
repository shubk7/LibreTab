#!/usr/bin/env bash
# Measure what one evdi output costs the running compositor.
#
# This is the end-to-end check for spike S7 (ADR-0030): the stock compositor
# renders the evdi output with llvmpipe, the patched one on the internal GPU.
#
# The full-screen animation costs the compositor time on its own, and on a
# 165 Hz laptop panel that baseline is larger than the evdi output itself. So
# the script measures the same animation with the evdi output on and off,
# alternating, and reports the pairwise difference:
#
#   evdi output cost = CPU with the evdi output mirrored - CPU with it disabled
#
# Alternating cancels slow drift and averaging several pairs separates the
# signal from the noise; the animation client runs once for the whole run so
# window startup does not land in a sample. It also prints which libkwin the
# running compositor actually mapped, so a stock and a patched run cannot be
# confused, and it verifies that KWin applied the mirror: kscreen-doctor
# reports success for a request it only queued, so a rejected configuration
# (for example EACCES while another process holds DRM master) would otherwise
# be measured as "the evdi output is free" (bug B-019).
#
# Usage: measure-cpu.sh [seconds] [evdi-output] [source-output] [pairs]
# Defaults: 30 seconds per window, DVI-I-1 mirrored from eDP-1, 2 pairs.
# 30 s shows the shape; use 90 s for a number worth recording.
#
# Needs the evdi module loaded (`sudo insmod ... initial_device_count=1`) and
# `kscreen-doctor`, `qml6`, `getconf`, `cargo`. It leaves no evdi output and
# no animation behind.
set -euo pipefail

duration=${1:-30}
evdi_output=${2:-DVI-I-1}
source_output=${3:-eDP-1}
pairs=${4:-2}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
binary="$repo/target/debug/examples/evdi_capture"
holder_log=/tmp/libretab-s7-holder.log

die() {
    echo "error: $*" >&2
    exit 1
}

[ -d /sys/module/evdi ] || die "evdi is not loaded; load the patched module first"
for tool in kscreen-doctor qml6 getconf pgrep; do
    command -v "$tool" >/dev/null || die "$tool is required"
done

pid=$(pgrep -x kwin_wayland | head -1)
[ -n "$pid" ] || die "kwin_wayland is not running"

# A locked session makes KWin reject output configuration (the DRM calls fail
# with EACCES), so every sample would be the lock screen with no evdi output.
# That is how the first S7 numbers were lost (B-019).
if [ -n "${XDG_SESSION_ID:-}" ] && command -v loginctl >/dev/null; then
    locked=$(loginctl show-session "$XDG_SESSION_ID" -p LockedHint --value 2>/dev/null || true)
    [ "$locked" = "yes" ] && die "the session is locked; unlock it before measuring"
fi

# Prefer the real mapped library. The private KWin binary has no file
# capabilities, so it is dumpable and /proc/<pid>/maps is readable. The
# distribution binary carries cap_sys_nice, which makes it non-dumpable and
# hides maps; for that case compare the compositor's start time with the
# override's mtime instead.
override="$HOME/.config/systemd/user/plasma-kwin_wayland.service.d/10-libretab-kwin-patch.conf"
loaded=$(grep -o '/[^ ]*libkwin[^ ]*' "/proc/$pid/maps" 2>/dev/null | head -1 || true)
if [ -n "$loaded" ]; then
    case "$loaded" in
        *libretab-kwin-patched*) lib="patched ($loaded)" ;;
        *) lib="distro ($loaded)" ;;
    esac
elif [ -f "$override" ]; then
    override_mtime=$(stat -c %Y "$override")
    hz=$(getconf CLK_TCK)
    btime=$(awk '/^btime/ {print $2}' /proc/stat)
    start_ticks=$(awk '{print $22}' "/proc/$pid/stat")
    kwin_start=$((btime + start_ticks / hz))
    if [ "$kwin_start" -gt "$override_mtime" ]; then
        lib="patched (maps unreadable; KWin started after the override)"
    else
        lib="distro (maps unreadable; KWin started before the override)"
    fi
else
    lib="distro (maps unreadable, no LibreTab override)"
fi

# kscreen-doctor --output, without the terminal colour escapes.
kscreen_dump() {
    kscreen-doctor -o 2>/dev/null | sed 's/\x1b\[[0-9;]*m//g'
}

# Print only the block describing one output of a kscreen-doctor dump.
output_block() {
    awk -v want="$2" '/^Output: / { keep = ($3 == want) } keep' <<<"$1"
}

disable_output() {
    kscreen-doctor "output.$evdi_output.disable" >/dev/null
    sleep 2
    local block
    block=$(output_block "$(kscreen_dump)" "$evdi_output")
    grep -q $'^\tdisabled$' <<<"$block" ||
        die "KWin did not disable $evdi_output; the baseline would be wrong"
}

# Enable the output at the tablet mode, mirror the source onto it, and prove
# KWin applied it. kscreen-doctor's exit status only says the request was
# queued, so read the configuration back.
enable_output() {
    kscreen-doctor \
        "output.$evdi_output.enable" \
        "output.$evdi_output.mode.2000x1200@60" \
        "output.$evdi_output.mirror.$source_output" >/dev/null
    sleep 2
    local snap block index
    snap=$(kscreen_dump)
    block=$(output_block "$snap" "$evdi_output")
    index=$(awk -v w="$source_output" '$1 == "Output:" && $3 == w { print $2 }' <<<"$snap")
    grep -q $'^\tenabled$' <<<"$block" ||
        die "KWin did not enable $evdi_output (request queued, then rejected); see $holder_log"
    [ -n "$index" ] || die "output $source_output is not present"
    grep -qx $'\treplication source:'"$index" <<<"$block" ||
        die "KWin did not mirror $source_output onto $evdi_output; see $holder_log"
}

cleanup() {
    if [ -n "${workload:-}" ]; then
        kill "$workload" 2>/dev/null || true
        wait "$workload" 2>/dev/null || true
    fi
    kscreen-doctor "output.$evdi_output.disable" >/dev/null 2>&1 || true
    kill "$holder" 2>/dev/null || true
    wait "$holder" 2>/dev/null || true
}
trap cleanup EXIT

# Run the animation for $duration seconds and print kwin_wayland's CPU as a
# percentage of one core.
measure() {
    local hz t0 t1
    hz=$(getconf CLK_TCK)
    t0=$(awk '{print $14+$15}' "/proc/$pid/stat")
    sleep "$duration"
    t1=$(awk '{print $14+$15}' "/proc/$pid/stat")
    awk -v a="$t0" -v b="$t1" -v hz="$hz" -v d="$duration" \
        'BEGIN { printf "%.1f", (b-a)/hz/d*100 }'
}

# Build first and run the binary directly: `cargo run` would leave the example
# running after its wrapper is killed.
(cd "$repo" && cargo build -q -p libretab-display --example evdi_capture)

# Outlive every measurement window so the output never disappears mid-run.
LD_LIBRARY_PATH="$repo/target/evdi-patched/library" \
    "$binary" $((pairs * 2 * (duration + 6) + 60)) >"$holder_log" 2>&1 &
holder=$!

for _ in $(seq 1 30); do
    snap=$(kscreen_dump)
    [ -n "$(output_block "$snap" "$evdi_output")" ] && break
    sleep 1
done
snap=$(kscreen_dump)
[ -n "$(output_block "$snap" "$evdi_output")" ] ||
    die "KWin did not publish $evdi_output; see $holder_log"

# One animation for every window: starting the client per window would put its
# startup cost inside a sample.
qml6 "$here/spin.qml" >/dev/null 2>&1 &
workload=$!
sleep 3

on_values=()
off_values=()
# The first time the output is enabled KWin allocates its swapchain and warms
# up shaders, which costs far more than a steady-state frame. Do one unmeasured
# on/off cycle first so that cost does not land in the first sample.
enable_output
disable_output
for _ in $(seq 1 "$pairs"); do
    enable_output
    on_values+=("$(measure)")
    disable_output
    off_values+=("$(measure)")
done

first_frame=$(grep -m1 'first frame' "$holder_log" || true)
live=$(grep -c 'frames so far' "$holder_log" || true)

echo "kwin_wayland pid: $pid"
echo "libkwin loaded:   $lib"
echo "evdi output:      $evdi_output mirrored from $source_output (2000x1200@60)"
echo "evdi frames:      ${first_frame#evdi: first frame } (${live} heartbeat lines)"
echo "kwin CPU, evdi on:  ${on_values[*]}"
echo "kwin CPU, evdi off: ${off_values[*]}"
awk -v on="${on_values[*]}" -v off="${off_values[*]}" 'BEGIN {
    n = split(on, o, " ");
    split(off, f, " ");
    sum = 0; lo = -1; hi = 0;
    for (i = 1; i <= n; i++) {
        d = o[i] - f[i];
        sum += d;
        if (lo < 0 || d < lo) lo = d;
        if (d > hi) hi = d;
    }
    printf "evdi output cost:   %.1f%% of one core (mean of %d pairs, range %.1f-%.1f)\n",
        sum / n, n, lo, hi;
}'
