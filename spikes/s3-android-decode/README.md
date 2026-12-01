# Spike S3: Android H.264 decode on the Galaxy Tab S6 Lite

**Status: done (first real-device pass, 2026-12-01).** Glass-to-glass latency is
still unmeasured; see the follow-ups.

## Question

Can the tablet decode the host's low-latency H.264 stream with `MediaCodec`
onto a `SurfaceView`, and what does decoding cost? What are the real codec
capabilities of the Tab S6 Lite?

## Method

- Device: **SM-P620** (Galaxy Tab S6 Lite), Android 16, `arm64-v8a`, ADB over
  USB, developer options + USB debugging enabled.
- App: `android/` (`sh.libretab.app`), installed with `adb install -r`.
- Host: `libretabd --display fake` first, then `--display evdi` for the real
  desktop; NVENC H.264 at 2000x1200 and (after `kscreen-doctor
  output.DVI-I-1.mode.1920x1080@60`) at 1920x1080.
- Instrumentation: `VideoDecoder` records the wall time each access unit is
  queued and the time its output frame is released for rendering, keyed by
  presentation timestamp, and logs fps, average input->output latency and drop
  counts every 60 frames (`LibreTabDecoder` in logcat).
- Host encode time comes from `libretab status` (pipeline statistics).

## Result

**The vertical slice works on real hardware.** Numeric-comparison pairing with
matching codes on both screens, IK reconnect after `disconnect`/`connect`,
H.264 Annex-B decode at 2000x1200, and a compositor mode switch that reaches
the tablet as `SetMode` and reconfigures the decoder mid-stream.

Measured on the tablet:

| Stream | fps | avg input->output decode latency | dropped |
|---|---|---|---|
| 2000x1200, evdi desktop | 36-46 | 26-35 ms | 0 / ~1000 frames |
| 1920x1080, evdi desktop | 43-48 | 30-35 ms | 7 / ~3300 frames |

After moving output draining to its own thread (the first recommendation
below), the same stream measured **15-20 ms** instead of 26-35 ms, at the same
~36-43 fps. That single change roughly halved the decode segment.

Other findings:

- `MediaCodecInfo.CodecCapabilities.FEATURE_LowLatency` is **not advertised**
  for `video/avc` on this device. `KEY_LOW_LATENCY = 1` is still set when
  configuring the decoder; it is not an error, just not a guarantee.
- The ~40-48 fps ceiling matches the host's evdi capture rate (~45-50 fps), so
  the tablet is not the obvious bottleneck. Host compositing (llvmpipe on the
  evdi output, see S1) is the first thing to optimize.
- Decode latency is roughly constant at ~30 ms (about two 60 Hz frames),
  independent of resolution, so it looks like decoder pipeline depth rather
  than throughput.
- Host encode time is ~7-9 ms/frame at 2000x1200 in a **release** build. A
  debug build of the daemon measured ~120 ms/frame because the BGRA -> YUV420P
  conversion is unoptimized Rust. Never measure latency with a debug daemon.
- The tablet accepted Annex-B with in-band SPS/PPS directly; no `csd-0`/`csd-1`
  handling was needed.
- Two app bugs were only found by this run: B-005 (host key read after
  `confirm()`) and the status-display bugs B-006/B-007.

## Recommendation

Keep `MediaCodec` + `SurfaceView`. Next steps, in order of expected win:

1. ~~Drain decoder output on its own thread~~ Done: ~30 ms -> ~16 ms.
2. Try `MediaFormat.KEY_PRIORITY = 0` (real-time priority) and re-measure;
   the low-latency feature flag is not available here.
3. Attack the host capture rate (KWin's software compositing of the evdi
   output), since that currently caps the stream at ~45-50 fps.
4. Measure glass-to-glass latency with a timer on the virtual output and a
   photo of both screens; the numbers above are only the decode segment.

Not covered: Exynos vs Snapdragon differences, other tablets, 60 Hz sustained
with a busy desktop, and power/thermal behavior over long sessions.
