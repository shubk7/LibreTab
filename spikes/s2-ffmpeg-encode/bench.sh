#!/usr/bin/env bash
# Spike S2: can the available FFmpeg encoders produce low-latency H.264, and
# roughly how fast is each one on this machine?
#
# This is a throwaway measurement script for spikes/s2-ffmpeg-encode. It is not
# used by LibreTab and its numbers are machine-specific.
#
# Usage: DURATION=10 SIZE=2000x1200 FPS=60 BITRATE=12M \
#          bash spikes/s2-ffmpeg-encode/bench.sh
set -euo pipefail

OUT_DIR="${OUT_DIR:-/tmp/opencode/libretab-s2}"
DURATION="${DURATION:-10}"
SIZE="${SIZE:-2000x1200}"
FPS="${FPS:-60}"
BITRATE="${BITRATE:-12M}"
GOP="${GOP:-60}"
VAAPI_DEVICE="${VAAPI_DEVICE:-/dev/dri/renderD128}"

mkdir -p "$OUT_DIR"

run() {
  local name="$1"
  shift
  local out="$OUT_DIR/$name.h264"
  local log="$OUT_DIR/$name.log"
  local start end wall_ms

  printf '\n== %s ==\n' "$name"
  rm -f "$out" "$log"

  start=$(date +%s%N)
  if ! ffmpeg -hide_banner -nostdin -loglevel info \
    -f lavfi -i "testsrc2=size=$SIZE:rate=$FPS" \
    -t "$DURATION" -an "$@" -f h264 "$out" >/dev/null 2>"$log"; then
    printf 'FAILED\n'
    tail -n 6 "$log" | sed 's/^/  /'
    return 1
  fi
  end=$(date +%s%N)
  wall_ms=$(( (end - start) / 1000000 ))

  local size frames bframes keyframes fps ms_per_frame
  size=$(stat -c %s "$out")
  frames=$(ffprobe -v error -count_frames -select_streams v:0 \
    -show_entries stream=nb_read_frames -of csv=p=0 "$out")
  bframes=$(ffprobe -v error -select_streams v:0 \
    -show_entries frame=pict_type -of csv=p=0 "$out" | grep -c '^B' || true)
  keyframes=$(ffprobe -v error -select_streams v:0 \
    -show_entries frame=key_frame -of csv=p=0 "$out" | grep -c '^1' || true)
  fps=$(awk -v f="$frames" -v ms="$wall_ms" \
    'BEGIN { if (ms > 0) printf "%.1f", f * 1000 / ms; else print "n/a" }')
  ms_per_frame=$(awk -v f="$frames" -v ms="$wall_ms" \
    'BEGIN { if (f > 0) printf "%.2f", ms / f; else print "n/a" }')

  printf '  wall=%sms, %s ms/frame, %s encoded fps\n' \
    "$wall_ms" "$ms_per_frame" "$fps"
  printf '  frames=%s keyframes=%s bframes=%s bytes=%s\n' \
    "$frames" "$keyframes" "$bframes" "$size"
  printf '  artifact: %s\n' "$out"
}

printf 'S2 FFmpeg encode spike\n'
printf 'size=%s fps=%s duration=%ss bitrate=%s gop=%s\n' \
  "$SIZE" "$FPS" "$DURATION" "$BITRATE" "$GOP"
ffmpeg -hide_banner -version | head -n 1

status=0
run software-libx264 -c:v libx264 -preset ultrafast -tune zerolatency \
  -b:v "$BITRATE" -maxrate "$BITRATE" -bufsize 1M \
  -bf 0 -g "$GOP" -force_key_frames "expr:gte(t,n_forced*2)" || status=1

run nvidia-nvenc -c:v h264_nvenc -preset p1 -tune ll -rc cbr -zerolatency 1 \
  -b:v "$BITRATE" -maxrate "$BITRATE" -bufsize 1M \
  -bf 0 -g "$GOP" -forced-idr 1 \
  -force_key_frames "expr:gte(t,n_forced*2)" || status=1

run intel-vaapi -vaapi_device "$VAAPI_DEVICE" \
  -vf format=nv12,hwupload -c:v h264_vaapi -rc_mode CBR -async_depth 1 \
  -b:v "$BITRATE" -maxrate "$BITRATE" -bf 0 -g "$GOP" \
  -force_key_frames "expr:gte(t,n_forced*2)" || status=1

printf '\nLogs and bitstreams: %s\n' "$OUT_DIR"
exit "$status"
