# Capture rate on evdi: compositor or encoder?

**Date:** 2026-12-03
**Environment:** CachyOS, kernel 7.3.6-3-cachyos, KDE Plasma on Wayland (KWin
6.8.3), evdi 1.15.1 (kernel module and `libevdi` built from source), Intel iGPU
+ Nvidia dGPU, 1920x1200@165 Hz internal panel. Release build of
`libretab-display`; content was a full-screen 60 fps `testsrc2` (or `glxgears`)
so the compositor had continuous damage.

## Question

Spike S3 measured 45-58 fps through the host while the tablet could decode
faster. `libretab status` showed `capture` waiting ~20 ms and `encode` under
10 ms. Is the compositor's evdi path the limiter, or the encoder?

## Method

`crates/libretab-display/examples/evdi_rate.rs` creates an evdi output, records
the interval between `update_ready` events (the compositor's commit cadence),
and samples `kwin_wayland` and its own CPU time. The panel and the virtual
output were mirrored with `kscreen-doctor`, both at scale 1.0, and the example
ran for 15 s per scenario. The module was loaded with
`sudo insmod .../evdi.ko initial_device_count=1`; no install.

| Scenario | Virtual output | Panel | Frames / time | Rate | Interval p50 | KWin CPU | Grab CPU |
|---|---|---|---|---|---|---|---|
| 1. scaled mirror | 2000x1200@60 | 1920x1200@60 | 748 / 15.01 s | 49.8 fps | 19.1 ms | 33% | 17% |
| 2. 1080p mirror | 1920x1080@60 | 1920x1080@60 | 735 / 15.02 s | 48.9 fps | 19.4 ms | 19% | 16% |
| 3. 1:1 1200p mirror | 1920x1200@60 | 1920x1200@60 | 719 / 15.01 s | 47.9 fps | 19.7 ms | 21% | 17% |
| 4. high refresh | 1920x1200@165 | 1920x1200@165 | 1797 / 15.01 s | 119.7 fps | 7.8 ms | 30% | 36% |

"Grab CPU" is this process copying evdi's buffer into ours; it is not on the
compositor's critical path. In scenario 3, `glxgears -fullscreen` on the panel
reported 59.997 fps in its first five seconds while evdi captured 48 fps, so the
panel itself was presenting at 60 Hz at the same time.

Raw logs (not committed): `/tmp/opencode/capture-rate/`.

## Result

The achievable commit rate is roughly

```
1 / (vblank interval + 2-3 ms)
```

not `1 / vblank interval`: ~50 fps at 60 Hz, ~120 fps at 165 Hz. The extra time
does not depend on resolution (1080p 1:1, 1200p 1:1 and the 2000x1200 scaled
mirror all land at 48-50 fps), and neither process is CPU-saturated, so it is
not pixel throughput, scaling or the encoder.

The cause is evdi's deferred page flip. `evdi_painter_set_vblank()` stores the
pageflip event whenever there are dirty rectangles instead of sending it; the
client's `evdi_painter_grabpix_ioctl()` copies the composed framebuffer and only
then sends the stored event. KWin's render loop takes that event's timestamp as
the frame's presentation time and schedules the next frame one vblank after it
(`RenderLoopPrivate::notifyVblank` / `scheduleRepaint`). The copy therefore adds
to the interval instead of overlapping it. KWin's safety margin can absorb at
most 3 ms of this (`drm_commit_thread.cpp`), which is why a 60 Hz virtual output
settles at ~50 fps.

The encoder was never the limit: at 2000x1200 it takes ~7-9 ms in a release
build, well inside a 16.7 ms frame. With the compositor offering at most ~50
frames per second, no encoder change can raise the stream above that.

This is a KWin/evdi property, not a LibreTab bug. KWin 6.8's screencast has a
separately fixed limiter (KDE bug 524129, Plasma 6.8), but that code path does
not add a synchronous copy to the compositor's commit and is the documented
fallback in ADR-0003.

## Recommendation

1. **Do not optimize the encoder for frame rate.** The host is capture-bound on
   evdi. Recorded in ADR-0026.
2. Keep evdi as the extended-output path. For mirroring, a KWin screen-cast
   backend (PipeWire, DMA-BUF, no evdi copy) is the way to reach the panel's
   refresh rate and is the already documented fallback; it needs a portal
   permission flow and belongs in a later milestone.
3. A host-only higher-refresh virtual mode (the panel runs at 165 Hz natively)
   could make capture fresher, but a 60 Hz tablet still shows 60 fps, and the
   tablet currently advertises only 60 Hz modes. The pipeline now gates encoded
   frames to the stream refresh (`FrameCadence`), so a faster capture no longer
   over-delivers; what remains is the capture/stream mode split that gives the
   virtual output a higher refresh than the tablet's stream mode. That split
   needs its own ADR before implementation.
4. Re-run this measurement after a KWin or evdi update; if the commit path
   stops counting the copy, the 50 fps ceiling should disappear.

## Follow-up (2026-12-03): complete the page flip at commit

`evdi_painter_set_vblank()` defers the flip only to keep the compositor from
reusing the scanout buffer while the client copies it. A scratch patch (not
upstream) sends the flip at commit and lets the copy overlap the following
frame. It was built with the same clang flags as the stock module and measured
with the test pattern already running (30 s, 1920x1200@60 1:1 mirror):

| Source | Frames / time | Mean | Interval p50 | Steady state |
|---|---|---|---|---|
| 60 fps | 1788 / 30.01 s | 59.6 fps | 15.4 ms | ~65 fps |
| 120 fps | 1791 / 30.01 s | 59.7 fps | 15.5 ms | ~65 fps |

The first ~7 s are the mirror setup; from second 10 on the per-second counter
is a steady 65-66, so the ~50 fps ceiling is gone. The 65 fps is KWin's safety
margin: the flip timestamp is now the commit time, which is
`targetPageflipTime - safetyMargin`, and the next target is one vblank after
that timestamp, so the frame clock runs slightly fast. The patch alone
therefore over-delivers for a 60 Hz stream.

`DisplayPipeline` now has a `FrameCadence` gate
(`crates/libretab-core/src/pipeline.rs`) that encodes at most one frame per
stream interval, using the capture timestamps. A 65 Hz capture yields exactly
60 encoded frames per second; a 30 Hz capture passes through unchanged. The
gate is required before the patch can ship: without it the host would send
~65 fps into a stream whose `StartDisplay` mode says 60 Hz.

The patch is vendored in `packaging/evdi/` and built with `just evdi-patch`
(ADR-0027). It stays opt-in: stock evdi keeps working at ~50 fps, and the
README documents the scanout-buffer trade-off and the version pin. The
no-patch alternative (a higher-refresh virtual mode plus the same gate) is not
planned because KWin composites evdi with llvmpipe and the extra mode is
user-visible.

## Reproduce

```sh
# Build and load the module variant to measure (see docs/DEVELOPMENT.md):
just evdi-stock          # or: just evdi-patch
sudo insmod target/evdi-stock/module/evdi.ko initial_device_count=1   # needs root
export LD_LIBRARY_PATH=$PWD/target/evdi-stock/library

# The cadence of the output itself:
cargo run --release -p libretab-display --example evdi_rate -- 15 2000x1200@60
```

While it runs, mirror the panel onto the new `DVI-I-1` output
(`kscreen-doctor output.DVI-I-1.mode.2000x1200@60 output.DVI-I-1.mirror.eDP-1`)
and play full-screen 60 fps content. `just evdi-rate` wraps the build; the
module must already be loaded. The headline numbers in the tables above come
from a real `libretabd` session against the tablet with `libretab status`
rates (see the follow-up sections), because a session is what the stream
actually sees.

Two measurement traps learned on this bench:

- `evdi_rate`'s own output is a red herring unless KWin actually enables it.
  When the daemon is not running, kscreen leaves the fresh output unenabled
  and the example still receives ~26 fps of frames, which says nothing about
  a real session. The numbers that matter come from a real `libretabd`
  session (its output shows up in `kscreen-doctor -o` as enabled with
  `replication source` set).
- The capture rate tracks the desktop workload, not a fixed ceiling. Same
  machine, same patched module, real daemon session: full-screen 60 fps
  content 62-65 fps, a spinning GL window 47-57 fps, a terminal printing
  timestamps ~26-27 fps (KWin misses every other vblank deadline on small
  sporadic damage; `evdi_rate`'s interval p50 sits at exactly 2 vblanks). The
  stream can only ever show what the compositor commits.

## Follow-up (2026-12-03): encoder budget under load (B-014)

With the compositor no longer the only limiter, the encoder had to fit the
frame budget too. Per-stage timing of the old three-pass conversion, under
the same desktop load:

| Stage | Old (3 passes) | New (1 pass) |
|---|---|---|
| convert (BGRA→YUV420P, 2000x1200) | ~7.4 ms | ~2.6 ms |
| NVENC `send_frame` | ~2.4 ms | ~2.6 ms |
| encode p50 (`libretab status`) | 14-15 ms | 5.1 ms |

The old conversion walked the 9.6 MB capture buffer once per plane, so the
second and third passes always read cache-evicted lines; the synthetic bench
hid this because a warm, isolated frame encodes faster than a freshly
captured one. Capture + encode + send now totals ~7.7 ms against the 16.7 ms
budget, and the compositor's own slack no longer competes with a CPU-bound
conversion (B-014 for the ledger entry).

A parallel conversion (row pairs over up to 8 scoped threads) was built and
rejected: it converted 2 ms faster on its own but stalled NVENC's input
upload by ~6 ms — freshly dirtied cache lines from many cores collide with
the DMA read — so total encode time went from 5.7 ms to 10.6 ms. The shipped
converter is single-threaded on purpose.

End-to-end acceptance, real daemon + Tab S6 Lite, patched module,
full-screen 60 fps content, this conversion: capture 62-65 fps, stream
57-60 fps (`FrameCadence` skips ~5 fps of surplus capture; KWin misses the
occasional vblank under load), 0 dropped packets, encode p50 5.1 ms,
glass-to-glass dominated by the same 33-83 ms envelope as before.

## Follow-up (2026-12-03, evening): same-day stock vs patched A/B

Both modules built from the same v1.15.1 source (`just evdi-stock` /
`just evdi-patch`), same boot day, same protocol: real `libretabd` session,
Tab S6 Lite, full-screen 60 fps `testsrc2` mirrored onto the 2000x1200@60
output, rates read from `libretab status` over 10-12 s windows.

| Metric | stock | patched |
|---|---|---|
| capture | 39-41 fps | 62-65 fps |
| encoded (the stream) | 39-41 fps | 57-60 fps |
| cadence skips | ~0 (capture never reaches 60) | ~5/s |
| encode p50 | ~14.4 ms | ~5.1 ms |
| capture p50 | ~5.1 ms | ~2.5 ms |

The patched module wins twice: it removes the copy from KWin's commit path
(39→62-65 fps) *and* removes the copy's memory traffic from the system, so
the NVENC upload stops contending and encode p50 falls from ~14 ms to ~5 ms.
On stock the `FrameCadence` gate correctly stays idle — capture never
reaches the stream rate, so there is nothing to throttle.

Operational lesson from the swap: once a session has run, **the module
cannot be swapped without a logout/reboot**. The daemon releases the card on
disconnect, but Xwayland keeps it open; killing Xwayland does not help
because KWin respawns it within ~200 ms and it re-grabs the card before an
`rmmod` can run (tried twice, including inside a single privileged shell).
Load the module you want right after boot, before the first session.
