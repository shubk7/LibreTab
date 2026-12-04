# Spike S5: portal screen-cast capture (Wayland, compositor-agnostic)

**Status: in progress.** Results go into this file, then into `docs/DECISIONS.md`
and the risk table in `docs/ROADMAP.md`.

## Question

Can the XDG desktop portal (`org.freedesktop.portal.ScreenCast`) plus PipeWire
replace evdi's damage-driven capture for the host side of a stream, with:

1. a real-monitor frame cadence (vsync-locked, no bursty silence on a static
   screen),
2. a pixel format the encoder can consume without an extra colour conversion,
3. acceptable CPU cost (no full-frame copy per frame if DMA-BUF is available),
4. lower or equal glass-to-glass latency than evdi, and
5. no compositor-specific code (KWin, mutter and wlroots all implement the
   portal)?

This decides ADR for the portal capture backend (the "B" half of the
real-monitor model; "A", idle-frame repetition, is ADR-0028).

## Method

`src/main.rs` is a throwaway Rust probe:

1. Opens `org.freedesktop.portal.ScreenCast` through `ashpd`, creates a session
   and asks for a single **monitor** (`SourceType::MONITOR`, multiple off).
2. Starts the session (the compositor shows its screen picker), reads the
   returned PipeWire node id, size and position, and opens the remote fd with
   `OpenPipeWireRemote`.
3. Connects a PipeWire capture stream, preferring `BGRx` (byte order matches
   the encoder's BGRA8 input) and requesting up to 60 fps.
4. Samples for 15 s and records: negotiated format/size/framerate, host-clock
   inter-frame intervals, the compositor's `spa_meta_header` pts deltas,
   whether `SPA_META_VideoDamage` is present, and whether consecutive frames
   actually changed (cheap sampled fingerprint). It also writes the first
   frame to `/tmp/opencode/s5-frame.bgra` and reports process CPU time from
   `/proc/self/stat`.

### Run

```sh
cd spikes/s5-screencast
cargo run --release
```

A screen-share dialog appears; pick the monitor and click Share. Pass the
printed restore token back in to skip the picker next time:

```sh
LIBRETAB_SC5_TOKEN='...' cargo run --release
```

The probe needs a running compositor session and a portal backend
(`xdg-desktop-portal-kde` on Plasma). It does not need root.

## Environment

- CachyOS, kernel 7.3.7-2-cachyos, KDE Plasma 6.8 on Wayland.
- Intel iGPU + Nvidia RTX 4050 (hybrid), 16 GB RAM.
- Laptop panel 1920x1200 @ 165 Hz (scale 1.1); tablet modes 2000x1200,
  1920x1080, 1280x800 @ 60 Hz.

## Results (2026-12-04, KWin 6.8.3)

Two runs, same 15 s sample: one with a static desktop and one with a
full-screen `testsrc2` at 60 fps so every pixel is damaged.

| | static desktop | full-screen 60 fps motion |
|---|---|---|
| negotiated format | `BGRx` 1920x1200, `framerate 0/1` | same |
| buffer | 9,216,000 B, stride 7680, offset 0 | same |
| frames | 398 in 15.03 s = **26.5 fps** | 1098 in 15.00 s = **73.2 fps** |
| host interval | p50 36.8 ms, p95 48.5 ms, max 497 ms | p50 12.3 ms, p95 18.6 ms, max 24.7 ms |
| frames that changed | 331 (83%) | 900 (82%) |
| `SPA_META_VideoDamage` | absent (0/398) | absent (0/1098) |
| process CPU (receive only) | 0.9% of one core | 2.4% of one core |

The portal-reported stream size is the **logical** compositor size
(`1745x1091` at scale 1.1); the actual buffer is the physical `1920x1200`.
Mode mapping must use the buffer size, not `Stream::size()`.

### What this answers

1. **Cadence: no.** KWin's portal screen-cast is damage-driven like evdi. It
   goes silent on a static screen (26 fps here) and follows damage under load
   (73 fps with full-screen motion). It is not a fixed vsync signal and does
   not by itself make the tablet behave like a real monitor. Idle-frame
   repetition (ADR-0028) stays the cadence mechanism; the portal does not
   replace it.
2. **Format: yes.** `BGRx` at 1920x1200, stride 7680, is exactly the byte
   layout the encoder's BGRA8 path already consumes. No colour conversion
   beyond the existing BGRA→YUV step.
3. **CPU: promising.** ~2.4% of one core to receive and fingerprint a
   1920x1200 stream under full motion, with no explicit full-frame copy. That
   is cheaper than evdi's compositor-side llvmpipe render plus copy (R-001),
   but the encode step and a fair end-to-end comparison are still to be
   measured.
4. **Damage metadata: absent.** KWin sends no `SPA_META_VideoDamage` here, so a
   backend would treat every buffer as full-frame (or fingerprint it). It also
   sends some unchanged buffers (~18%), which the existing `is_dirty` path
   would skip if the backend reported an empty damage list.
5. **Compositor-agnostic: yes in principle.** Only `org.freedesktop.portal.ScreenCast`
   and PipeWire were used. A restore token (printed on first run) skips the
   picker on later runs.

### Caveats

- The portal captures an **existing** monitor or window; it does not create a
  virtual output. This is a mirror path, not an extended desktop. Extending
  still needs evdi (or a compositor-specific virtual-output API, which the
  compositor-agnostic goal rules out).
- The static run's 497 ms maximum is a one-off stall (likely the picker or
  session transition), not steady-state jitter.
- Shm (`MAP_BUFFERS`) only. DMA-BUF import needs an EGL/Vulkan path and was not
  measured; that is where the remaining copy could be removed.

### Recommendation

Keep evdi as the extended-desktop backend and keep idle-frame repetition as
the cadence fix. Treat the portal path as a separate **mirror** capture
backend: it is compositor-agnostic, needs no kernel module, delivers the right
pixel format at a comparable or higher damage rate, and is cheap to receive.
Do not sell it as a latency fix for the extend path until an end-to-end
encode+send comparison exists.
