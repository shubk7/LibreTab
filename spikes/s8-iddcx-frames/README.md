# S8: IddCx frames to userspace

**Question.** Can the production IddCx driver copy swap-chain frames into
memory another process can read, at the monitor's refresh rate, without losing
frames across a live mode change — and what does that copy cost?

**Why it matters.** The Windows half of M3 is only a real display if the Rust
host receives pixels, not just a monitor that the OS paints. A UMDF driver
cannot hand a D3D11 texture to another process, so the frames have to cross the
process boundary through a copy. Linux already works (S1): evdi delivers BGRA
frames through `/dev/evdi` and the pipeline encodes them. The Windows transport
has to be as usable, and it must keep the desktop image away from ordinary
users.

**Method.**

1. Driver (`driver/windows/`):
   - `SwapChainProcessor` acquires each frame, copies the surface into a
     staging texture, maps it and calls `FrameSink::Publish`. A repeated
     `PresentationFrameNumber` with no dirty or move regions is skipped, and
     hardware-protected surfaces are dropped. `EvtAdapterCommitModes` records
     the committed refresh rate for the frame header.
   - `FrameSink` creates `Global\LibreTabFrames.<generation>` (a 4096-byte
     header plus three slots) and `Global\LibreTabFramesReady.<generation>`
     (auto-reset), both with SDDL `D:P(A;;GA;;;SY)(A;;GA;;;BA)`. Publishing
     uses a seqlock per slot. A new size closes the ring and bumps the
     generation; a refresh-only change is written into the header in place.
   - A consumer increments `consumer_heartbeat`; the driver copies only while
     that changed within two seconds, but always publishes the first frame so a
     consumer can attach to an idle desktop. `GET_FRAME_INFO`
     (`0x00226004`) returns a 40-byte `LibreTabFrameInfo`.
2. Rust host:
   - `crates/libretab-display/src/windows_frames.rs` maps the section and event,
     validates the header against the IOCTL result, copies the newest complete
     even slot, re-reads the sequence (a changed value discards the copy) and
     returns a `CapturedFrame` in BGRA. Twenty consecutive empty waits trigger
     a generation check; a changed generation is reported as "reopen".
   - `examples/swdevice.rs --capture SECONDS` prints geometry, per-frame
     timestamps, throughput, distinct sampled frames, non-zero share and the
     producer/consumer counters.
3. VM harness (`just vm-driver win11 frames`):
   - `scripts/windows/animate-desktop.ps1` runs in the interactive console
     session and moves a box with a 16 ms WinForms timer, so the compositor
     keeps presenting. It places the window on the 2000x1200 display when one
     exists.
   - The capture client runs over SSH, which is elevated and may therefore open
     the section.
   - The stage captures 5 s at 2000x1200, switches the display to 1920x1080@60
     through `check-display.ps1`, captures again and switches back. A new
     surface size must appear as a new generation and a new geometry.
   - A stage fails unless it sees at least 20 frames, at least two distinct
     sampled frames and the expected size.
4. Diagnostics: a PowerShell probe opened the event and section directly to
   prove both objects and the heartbeat page are shared with the `LocalService`
   driver host while the Rust consumer was attached.

**Environment.**

- Host: CachyOS, libvirt/qemu, the persistent `win11` dev overlay.
- Guest: Windows 11 build 26300, the production `LibreTabIdd` package staged as
  `oem2.inf`, the Rust host built for `x86_64-pc-windows-msvc`.
- The console display topology during the run: primary 1280x800, the LibreTab
  monitor at `\\.\DISPLAY25`, extended to the right at 2000x1200@60.
- Everything test-signed; the certificate is trusted only in this VM.

**Result. Works, including live mode changes (2026-12-09).**

- At 2000x1200 the capture read a 28,807,168-byte section (4096 + 3 x
  9,601,024) with a 60000 mHz refresh and 8000-byte stride. A 5 s run took 133
  frames (26.5 fps) with 17 distinct sampled frames (55% non-zero bytes),
  zero seqlock retries and every published frame delivered.
- After switching to 1920x1080@60 the ring came back as a new generation
  (5143720) with stride 7680, 122 frames in 5.04 s (24.2 fps) and 23 distinct
  samples; switching back to 2000x1200@60 kept the display usable.
- An earlier, faster run took 155 frames in 5.03 s (30.8 fps). The rate tracks
  the animated window's present rate, not the transport: the capture loop never
  reported a retry, and the driver's `publish_count` matched the delivered
  frames.
- `drop_count` rises before the consumer attaches (the desktop is animating
  while the harness waits), which is the intended heartbeat behavior. Once
  attached, `heartbeat_seen` advances and nothing is dropped for liveness.

**Recommendation.** Keep the shared-ring transport (ADR-0033). It is simple,
versioned on both sides with compile-time layout checks, and works across a
mode change. Two follow-ups:

- Measure the readback + copy at a full-screen 2000x1200@60 desktop on target
  hardware before calling the latency acceptable (R-017). If it is too
  expensive, the next step is a GPU-side copy into a shared DXGI texture, not a
  redesign of the control ABI.
- The section is administrator-only, so it does not answer R-016. If the daemon
  stays unprivileged, the privileged host must forward frames to it over a
  second local channel; that is a separate design decision.
