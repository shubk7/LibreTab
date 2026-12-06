# Spike S3: Android H.264 decode on the Galaxy Tab S6 Lite

**Status: done (2026-12-01, glass-to-glass measured 2026-12-02).**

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
~36-43 fps. That single change roughly halved the decode segment. A later run
after the `snow` 0.10.2 update measured **10-16 ms at 44-58 fps**.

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

## Glass-to-glass latency (2026-12-02)

Method: the evdi output (`DVI-I-1`) mirrors the laptop panel with
`kscreen-doctor output.DVI-I-1.mirror.eDP-1`, and `latency-clock.html` (in this
directory) is opened fullscreen in the host browser. The page shows the host
wall clock with milliseconds, so the tablet displays the same clock one encode
and one decode later. A phone photo of both screens in the same frame then
reads the host time and the tablet time directly; the difference is the
glass-to-glass latency.

The setup matters, and the first attempt got three things wrong:

- **Refresh rate.** A 165 Hz panel shows a frame up to 6 ms newer than the
  60 Hz evdi snapshot being encoded, and the tablet shows one of those 60 Hz
  frames, so every reading is inflated by `delta_tablet - delta_host` (about
  +5 ms on average, up to +17 ms). Both outputs now run at 60 Hz.
- **Scale.** At 110% the host logical desktop is 1746x1091, so KWin rescales
  it into the 2000x1200 evdi buffer with llvmpipe. Both outputs now use scale
  1.0, so the only scaling is the aspect-ratio fit of 1920x1200 onto 2000x1200.
- **Fullscreen.** The app's own header plus the Android status and nav bars
  shrank the video surface to roughly 2000x950, so the stream was a rescaled
  copy of the desktop. The app now hides the system bars and the header while
  streaming, and the surface is the full 2000x1200 panel (B-010).

Five photos in that configuration, all with sharp digits:

| Photo | Host | Tablet | Difference |
|---|---|---|---|
| 1 | 14:10:05.491 | 14:10:05.408 | 83 ms |
| 2 | 14:10:02.558 | 14:10:02.524 | 34 ms |
| 3 | 14:09:29.790 | 14:09:29.725 | 65 ms |
| 4 | 14:09:32.567 | 14:09:32.492 | 75 ms |
| 5 | 14:09:25.658 | 14:09:25.625 | 33 ms |

**Glass-to-glass latency is 33-83 ms, median ~65-75 ms (2-5 frames of 60 Hz)**
at 2000x1200, NVENC, release builds on both ends. The spread is real, not
camera error: the end-to-end stream runs at 45-55 fps, so one source frame is
18-22 ms, and the frame the tablet is showing at any instant lands anywhere in
that window depending on where the capture/encode and decode/render queues sit.
The earlier 69-79 ms figure came from the 165 Hz / 110% setup and is
superseded; it is close to the median by coincidence.

Where the time goes: ~6-9 ms host encode, ~10-16 ms tablet decode
input->output, and one 16.7 ms frame each for host composition and tablet
scanout, which already accounts for the ~33 ms floor. Everything above that is
queueing. The host capture rate is the limiting factor: KWin composites the
evdi output with llvmpipe (S1), which holds the stream at 45-58 fps rather
than 60, so the source cadence itself is a frame or more of jitter.

## Recommendation

Keep `MediaCodec` + `SurfaceView`. Next steps, in order of expected win:

1. ~~Drain decoder output on its own thread~~ Done: ~30 ms -> ~16 ms.
2. Try `MediaFormat.KEY_PRIORITY = 0` (real-time priority) and re-measure;
   the low-latency feature flag is not available here.
3. Attack the host capture rate. Follow-up (2026-12-03): it is KWin's
   synchronous evdi commit copy, not the llvmpipe compositing or the encoder;
   a 60 Hz virtual output settles at ~50 fps and a 165 Hz one at ~120 fps
   (ADR-0026, `docs/bench/2026-12-03-evdi-capture-rate.md`). The encoder
   already fits in the interval; the pageflip-at-commit evdi patch (ADR-0027,
   required) removes the copy from the interval and reaches 60 fps. KWin's
   llvmpipe compositing is a separate KWin bug (R-001).
4. Replace the photo method with a timestamp-based one before quoting a
   single number: the frame header already carries `pts_us`, so logging the
   host wall clock once per session and the tablet's display time per frame
   would give a per-frame distribution instead of five samples.
5. ~~Measure glass-to-glass latency~~ Done: 33-83 ms, median ~65-75 ms.

Not covered: Exynos vs Snapdragon differences, other tablets, 60 Hz sustained
with a busy desktop, and power/thermal behavior over long sessions.

Not covered: Exynos vs Snapdragon differences, other tablets, 60 Hz sustained
with a busy desktop, and power/thermal behavior over long sessions.
