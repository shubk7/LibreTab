# Spike S2: FFmpeg low-latency H.264 encode

**Question.** Can FFmpeg give us a low-latency H.264 stream on the dev machine's
three available paths (software `libx264`, NVIDIA `h264_nvenc`, Intel
`h264_vaapi`), with no B-frames and on-demand IDR? What is the rough encode cost
per frame at the tablet's native 2000x1200@60?

**Method.** Throwaway script `bench.sh` feeds a `testsrc2` pattern at
2000x1200@60 into each encoder for 10 seconds at a 12 Mbit/s CBR target, with
B-frames disabled and a keyframe forced every two seconds. It records wall time,
frame count, keyframe count and B-frame count. `ffprobe` reads the encoded
bitstream back. No hardware display capture is involved: this measures the
encoder, not the whole pipeline.

Run:

```
bash spikes/s2-ffmpeg-encode/bench.sh
```

**Environment.** CachyOS, KDE Plasma/Wayland, Intel iGPU + NVIDIA RTX 4050
laptop GPU, FFmpeg (see the log line printed by the script), VA-API 1.24 with
the Intel iHD driver.

**Result.** All three paths encode 2000x1200@60 with zero B-frames and an IDR
every two seconds (10 keyframes in 600 frames). Three runs after the first:

| Encoder | ms/frame (runs) | Encoded fps | Notes |
|---|---|---|---|
| `h264_nvenc` (RTX 4050) | 1.96, 2.00, 2.29 | ~500 | One cold-start run took 5.09 ms/frame (3.1 s wall); see below. |
| `libx264` (software, ultrafast) | 2.62, 2.63, 2.69 | ~380 | Plainly fast enough at this resolution. |
| `h264_vaapi` (Intel iGPU, `async_depth=1`) | 4.54, 4.55, 4.60 | ~220 | `async_depth=2` (the default) was ~3.5 ms/frame, but buffers a frame. |

Bitstreams were 14.0-15.2 MB for 10 s, i.e. roughly the 12 Mbit/s target.

The NVENC cold-start outlier is reproducible when the dGPU has been idle: the
first run after a pause took ~3.1 s instead of ~1.2 s. That is a power/clock ramp,
not an encoder failure. The backend should pre-warm the encoder on connect and
still tolerate a slow first keyframe (drop frames rather than queue them).

Caveats: `testsrc2` is a synthetic, easy-to-encode source, and this measures
encode only, writing to a file. It is not glass-to-glass latency and says nothing
about real desktop content or capture cost.

**Recommendation.** Implement the FFmpeg backend behind the `Encoder` trait with
this order: `h264_nvenc` (`-preset p1 -tune ll -rc cbr -zerolatency 1 -bf 0
-forced-idr 1`), then `h264_vaapi` (`-rc_mode CBR -async_depth 1 -bf 0`), then
`libx264` (`-preset ultrafast -tune zerolatency -bf 0`). Probe encoders at
startup and fall back in that order. Force an IDR every two seconds and on
request. Pre-warm the hardware encoder, and keep the bounded/drop-oldest queue in
front of it so a clock ramp or a slow frame never grows latency.

Still unverified: intra-refresh instead of periodic IDR, quality on real desktop
content, and the glass-to-glass split between capture, encode, network and
decode. Measure those on real hardware (Tier 3), not from this spike.
