# Roadmap

No dates. Milestones are ordered by dependency and by feature priority.

**Release 1.0 happens when M6 is complete** (milestones M1 to M6). Drawing tablet mode (M7) and the stream deck (M8) come after 1.0.

Legend: `[ ]` not started, `[~]` in progress, `[x]` done.

## M0: Foundations and spikes

Goal: remove the biggest unknowns before building on them. Each spike is time-boxed, lives in `spikes/`, and ends with a written result in DECISIONS.md and the "Known risks" table below.

- [x] **S1 evdi on the dev laptop (KDE Wayland):** create an output with a custom EDID, see all modes in KDE display settings, capture frames, check behavior with Intel + Nvidia hybrid graphics, measure CPU cost at 1080p60 and at the tablet's native resolution. (`spikes/s1-evdi/` verified all of it: the output appears as `DVI-I-1` with the EDID modes, capture is correct, and 2000x1200 costs ~3.3 ms/frame for the copy plus ~17% of one core for KWin's llvmpipe compositing. KWin 6.7+ composites evdi in software because it has no render node; the client must keep an update request outstanding or KWin reports pageflip timeouts.)
- [~] **S2 FFmpeg low-latency encode:** test pattern to H.264 via NVENC, VAAPI and software. (`spikes/s2-ffmpeg-encode/` verified all three paths at 2000x1200@60 with no B-frames, a 2-second IDR interval and ~2-4.6 ms/frame encode time; intra-refresh, real desktop content and glass-to-glass measurement remain.)
- [x] **S3 Android decode:** receive H.264 over ADB and decode with `MediaCodec` to a `SurfaceView`. (`spikes/s3-android-decode/`: pairing, IK reconnect and mode switching all work on the Tab S6 Lite; 45-58 fps and ~10-16 ms input->output decode latency at 2000x1200, `FEATURE_LowLatency` is not advertised on this device, and glass-to-glass is 33-83 ms (median ~65-75 ms), limited by the host's software-composited evdi capture rate.)
- [x] **S4 IddCx in a VM:** build Microsoft's sample/existing IDD driver, install with test signing, create a monitor with a custom mode list. (`spikes/s4-iddcx/` verified it on Windows 11 26100: a test-signed UMDF2 driver installs, creates an edid-less monitor, the OS offers `1024x768@60`, `1920x1080@60` and `2000x1200@60`, switching to 2000x1200@60 succeeds, and uninstall/reinstall recreates the monitor. Frames-to-userspace was left to S8, which answered it in the production driver (ADR-0033).)
- [x] **S5 Noise + shared core:** `snow` XX/IK in `libretab-proto`, exposed to Kotlin through UniFFI with `cargo-ndk`; numeric code displayed on both sides. `crates/libretab-android` provides the bindings (tested against a simulated host, including IK reconnect and changed-key rejection), `scripts/android/build-rust.sh` builds the `.so` and generates the Kotlin, and `android/` shows the code and decodes video.
- [ ] **S6 Pen and touch:** record real S Pen `MotionEvent` fields; create a uinput tablet/touch device on KDE; verify output mapping; check Windows pointer injection pen fields. *(Pen fields measured on the Tab S6 Lite (`spikes/s10-spen`): real pressure, tilt+orientation, hover distance in hover events, one side button, no eraser, ~60 events/s with 4–8 historical samples. `spikes/s11-uinput-mapping` shows a uinput pen is created without sudo and accepted by libinput once `ABS_X/Y` carry a resolution, and records the D-Bus assignment that makes KWin put both devices on the virtual output. Output mapping is verified on the hardware; the Windows injection check is still open.)*
- [x] **S7 KWin evdi GPU rendering:** a display-only platform DRM device (evdi) was paired with KWin's llvmpipe software device; a small KWin `GpuManager` patch pairs it with the internal GPU (`spikes/s7-kwin-evdi-gpu/`, ADR-0030).
- [x] **S8 IddCx frames to userspace:** the production driver copies swap-chain frames into a shared section, the Rust host maps it and reads full-rate BGRA frames, and delivery survives a live mode change (`spikes/s8-iddcx-frames/`, ADR-0033; `just vm-driver win11 frames`).
- [x] **S9 Privileged display helper:** an elevated process duplicated an administrator-only section and event into a limited process in the same session; the limited side mapped the section, received all 30 events and wrote the heartbeat while its named open was denied (`spikes/s9-windows-privileged-host/`, ADR-0034).

- [x] Tooling: `justfile` recipes and scripts for what the spikes need, `.gitignore`, GitHub Actions CI skeleton
- [~] VMs, set up when first needed by the runbook in TESTING.md: Windows 11 guest (before S4) done — base image frozen, `just vm-test win11 smoke` green; KDE Plasma guest before the first Linux Tier 2 suite; Android emulator when app tests start

Exit criteria: each spike answered its question or showed the approach is wrong. If S1 fails badly, evaluate KWin virtual outputs before continuing (ADR-0003).

## M1: Linux display vertical slice (ADB)

- [~] Workspace, CI, `justfile`, `libretab-simclient`
- [x] Protocol v0: framing, channels, Noise XX pairing + IK reconnect
- [x] `ADB` transport (server-protocol client, device listing and app-socket open; tested against a mock ADB server and against a real Tab S6 Lite over USB)
- [x] `DisplayBackend` trait, EDID 1.4 builder, `FakeDisplay` and `EvdiBackend`: evdi verified on the real desktop (S1 and `just evdi-test`) and streamed to the Tab S6 Lite over ADB, including compositor mode switches
- [~] FFmpeg encoder (H.264) + display pipeline: `Encoder`, `DisplayPipeline` (with dirty-rect skipping) and `h264_nvenc`/`libx264` tested; VAAPI hardware frames and AMF/QSV remain
- [x] Android app: `android/` (Compose UI, SurfaceView + MediaCodec, abstract-socket accept, pairing/reconnect through UniFFI). Verified on the Tab S6 Lite with the fake and evdi backends, including mid-stream mode switches
- [x] Daemon + CLI (`libretab status/pair/connect`): trust store (ADR-0022), versioned IPC, ADB pairing/reconnect, session threads and FFmpeg pipeline; `--display evdi` and `--display fake` both work end to end
- [x] First end-to-end measurement of glass-to-glass latency (33-83 ms, median ~65-75 ms, at 2000x1200/60 Hz with NVENC and the Tab S6 Lite; both outputs at 60 Hz and scale 1.0, tablet fullscreen at its native mode, measured by photographing a millisecond clock on the host panel and the mirrored evdi output. See `spikes/s3-android-decode/README.md`)

## M2: Dashboard and background operation (Linux)

- [x] IPC API between daemon and clients (versioned postcard over a Unix socket, or a same-user named pipe on Windows)
- [x] Slint dashboard: devices, pairing (6-digit code with Accept/Reject), live status (session, backends, pipeline counters, per-stage latency) and streaming settings (bitrate, keyframe interval, idle-frame duplication) in `libretab-gui`; settings are stored in `config.toml` and changed over IPC (ADR-0025, ADR-0028)
- [x] Tray (StatusNotifierItem): `ksni` with an in-memory icon, menu showing the daemon state and Open dashboard / Disconnect / Quit; `--tray` starts hidden and closing the window hides it, while desktops without a watcher fall back to a visible window
- [x] `libretab doctor`: standalone, read-only checks (Wayland session and compositor, evdi module and node-add permission, libevdi, DRM nodes, data-directory permissions, daemon IPC, ADB), each failure naming the fix; non-zero exit on blocking problems
- [~] Linux `.tar.gz` bundle (`just dist`): daemon, CLI, dashboard, systemd user unit, desktop entry and icon, install/uninstall scripts; smoke-tested and uploaded as a CI artifact; `v*` tags build it in the release workflow and attach it to a GitHub release, which also carries the Windows `.zip` (M3)

## M3: Windows display parity

- [~] Minimal IddCx C++ driver: builds, installs and publishes a 2000x1200@60 monitor (edid-less, ADR-0031). The versioned control IOCTL applies live mode lists (target update in place, monitor re-creation when the description grows, ADR-0032) and is restricted to SYSTEM/Administrators. The swap-chain worker publishes changed frames into an administrator-only shared ring for the Rust host (ADR-0033); `just vm-driver win11 frames` verifies delivery and a live mode change
- [x] Windows `DisplayBackend`: `WindowsDisplayBackend` drives the helper over the local pipe, applies modes, maps duplicated ring handles and re-attaches when the ring generation changes
- [x] Windows privileged display helper (`libretab-display-host`): owns the software device and frame ring, applies modes and hands the unprivileged daemon duplicated section/event handles over a local pipe (ADR-0034; S9 verified the handle transfer, the VM `helper` stage exercises it end to end)
- [x] Windows daemon + dashboard + tray (daemon, named-pipe IPC, the Slint dashboard and the notification-area tray build and run in the VM; `just vm-driver win11 gui` checks the window and the tray icon)
- [x] `libretab doctor` on Windows: probes the display helper's pipe and frame ring instead of reporting the Linux-only evdi and DRM checks, and names the fix when the helper is missing
- [x] Windows encoder: `libretab-encode`'s FFmpeg backend builds against the n9.1 shared build with libclang, all 26 encoder tests pass in the VM and CI, and `dist.ps1` ships the FFmpeg DLLs so the installed daemon starts
- [~] Driver install/uninstall flow (test signing for now): test-sign + stage + the production Rust `SwDeviceCreate` host work in the dev VM via `just vm-driver`; `just vm-driver win11 installer` runs the bundle's own `install.ps1`/`uninstall.ps1` and verifies the installed files, driver device, helper task and doctor, while a signed user-facing installer is still missing
- [~] VM suite for driver install, mode enumeration, access control, the unprivileged path, daemon IPC, the dashboard and packaging: `just vm-driver win11 check` (default and live-update lists), `acl`, `helper` (limited client, elevated helper, live re-attach, doctor), `ipc` (named-pipe status/duplicate-bind/shutdown), `gui` (window and tray), `dist` (bundle contents) and `installer` (bundle install/uninstall) pass; they are not wired into CI yet
- [~] Windows `.zip` bundle with driver install/uninstall scripts (`just dist-windows`; CI builds the driver, encoder and bundle on `windows-2022` and the release workflow attaches the zip; the driver is test-signed, and a signed driver/installer is still missing)

## M4: Input

- [x] Touch and pen over the input channel (protocol 0.2; the app forwards the historical samples too)
- [x] Linux: uinput devices assigned to the virtual output through KWin's D-Bus device interface, with coordinates passed through (`crates/libretab-input`; `kscreen-doctor --json` gates on the output being enabled, udev rule in the bundle)
- [ ] Windows: pointer injection (touch and pen) through the elevated helper's synthetic pointer (design approved: `CreateSyntheticPointerDevice`/`InjectSyntheticPointerInput` with `PT_PEN` and `PT_TOUCH` in the elevated helper; not started, because the helper first has to learn where Windows placed the IddCx monitor — the injection coordinates are virtual-desktop pixels. See R-019.)
- [x] Pressure, tilt, buttons, hover where supported (Linux; the S Pen reports all four, the Tab S6 Lite has no eraser end)

## M5: Transports

- [ ] AOA
- [ ] USB tethering
- [ ] Wi-Fi: DNS-SD discovery and TCP transport are implemented (ADR-0035); validate on the physical tablet, then add the optional UDP datagram path for video/audio
- [ ] Transport switching and reconnect behavior

## M6: Camera, microphone, speakers (completing this milestone = release 1.0)

- [ ] Linux: v4l2loopback + PipeWire nodes
- [ ] Windows: Media Foundation virtual camera + virtual audio driver
- [ ] **Release 1.0:** version bump, GitHub release with the Linux `.tar.gz` and Windows `.zip`, release notes

## M7: Drawing tablet mode (after 1.0)

- [ ] Standalone mode and combined mode
- [ ] Area mapping, pressure curves, button bindings

## M8: Stream deck (after 1.0)

- [ ] Layout model and editor (Android)
- [ ] Actions (keys, launch, scripts, media controls)
- [ ] Quick switch between display and deck

## Later / ideas

- Slim the Windows FFmpeg: the full BtbN shared build makes the `.zip` ~86 MB (avcodec alone is 122 MB unpacked with every decoder); an encoder-only build (libx264 plus the hardware backends, no decoders/demuxers) would shrink the bundle and its install time
- Direct NVENC/VAAPI encoders where FFmpeg limits control
- HEVC and AV1 support
- Compositor-native Linux display backends
- Signed Windows driver
- Packaging: AUR package, `.deb`, `.rpm`, Windows installer
- Additional compositors and GNOME testing

## Known risks

Open design risks and unknowns, each answered by a spike or later work. (Actual bugs and their fixes go in [BUGS.md](BUGS.md).) IDs are `R-NNN`, never reused. Status: `open`, or `answered` with a link to the ADR or spike result.

| ID | Area | Risk | How we find out | Status |
|---|---|---|---|---|
| R-001 | Linux display | evdi performance or stability on hybrid Intel + Nvidia graphics under KDE Wayland; system-memory copy cost at high resolution/refresh | Spike S1 | answered (works; ~3.3 ms/frame copy + ~17% of one core for KWin's software compositing at 2000x1200. The commit rate is capped at ~50 fps on a 60 Hz virtual output because KWin copies the frame into evdi synchronously and counts that copy in every frame interval; ~120 fps at 165 Hz, independent of resolution (ADR-0026, `docs/bench/2026-12-03-evdi-capture-rate.md`). A pageflip-at-commit evdi patch removes the copy from the interval (steady state ~65 fps at 60 Hz, vendored as `packaging/evdi/`, ADR-0027); `FrameCadence` gates that to 60. The rate is workload-dependent (62-65 fps full-screen content, 47-57 a spinning GL window, ~26 small terminal damage — KWin misses vblank deadlines on sporadic damage; the stream follows the compositor). Stock evdi stays at ~40-50 fps depending on workload; the patch is required. Damage-driven capture goes silent on a static screen; the pipeline now repeats the last frame at the stream rate to keep a real-monitor cadence (ADR-0028), which does not raise the capture rate or reduce latency. KWin 6.7+ renders evdi outputs with llvmpipe because evdi has no render node, and 6.7.0 crashed on this path (KDE bug 521668); 6.8.3 is fine. KWin's llvmpipe compositing is a KWin `GpuManager` issue (a display-only platform device has no render node); a small KWin patch is carried in `packaging/kwin/` (ADR-0030, spike S7). With the patch the output is GPU-rendered (the plane format becomes `AB24`, RGBA, which userspace now accepts, B-018) and costs ~4% of one core at 2000x1200 with full-screen damage, against 10.9% on llvmpipe in the same like-for-like S7 measurement.) |
| R-002 | Linux packaging | evdi and v4l2loopback are DKMS modules: Secure Boot signing, breakage on new kernels, no Flatpak | Packaging work after M1 | open (the required pageflip patch in `packaging/evdi/` is a source build for now, so it does not change the DKMS story; ADR-0027) |
| R-003 | Windows | Driver signing: a public release with a signed driver needs attestation signing (EV certificate); test signing needs Secure Boot off | Decide funding/sponsorship before the first public release | open |
| R-004 | Encoding | FFmpeg encoder wrappers may not expose the low-latency controls we need (reference invalidation, intra refresh, slice output) | Spike S2 | open (NVENC/VAAPI/libx264 all produce no-B-frame low-latency streams; intra-refresh and real-content quality still to verify) |
| R-005 | Android | Real `MediaCodec` low-latency decode time and codec capabilities on the Tab S6 Lite | Spike S3 | answered (works at 45-58 fps with ~10-16 ms decode latency and 33-83 ms glass-to-glass, median ~65-75 ms; `FEATURE_LowLatency` is not advertised on this device. The host's evdi path caps capture at ~50 fps on a 60 Hz virtual output because KWin's synchronous evdi commit copy is counted in every frame interval (ADR-0026, `docs/bench/2026-12-03-evdi-capture-rate.md`); the encoder is not the limiter. `FrameCadence` now gates encoded frames to the stream refresh, so a faster capture no longer over-delivers; the vendored pageflip patch (`packaging/evdi/`, ADR-0027, required) reaches 60 fps. `libretab status` prints per-stage host timings to tell waiting for a compositor frame apart from encoding. See `spikes/s3-android-decode/`) |
| R-006 | Input | Exact S Pen fields (pressure, tilt, hover, buttons) and mapping of a uinput device to the virtual output on KWin | Spike S10/S11 | closed: fields measured; KWin binds each tablet/touchscreen to one output, so the devices are now assigned to the virtual output over D-Bus and coordinates pass through, verified end to end on the hardware 2026-12-14 (`activeOutputName` switches, B-066). |
| R-007 | Protocol | Noise message size limit (65535) vs frame chunking and priority behavior; future datagram nonce handling | Protocol v0 implementation + fuzzing | open (chunking, fuzz targets and the priority/drop queue are implemented; longer fuzz runs and the datagram path are pending) |
| R-008 | Testing | evdi inside a Linux VM may not work with virtual GPUs; Windows VM + Android emulator + builds on 16 GB RAM | Early VM harness trial | open |
| R-009 | Display | Tab S6 Lite is likely 60 Hz only; high-refresh behavior cannot be validated without another device | Acquire or borrow a second tablet | open |
| R-010 | Linux UX | Stock GNOME has no tray; touch-to-output mapping differs per compositor | Later compositor work | open |
| R-011 | Windows | Virtual audio driver base (e.g. SYSVAD) licensing and effort unknown; part of 1.0 (M6) | Research before M6 | open |
| R-012 | Scope | 1.0 includes both OSes, all four transports, input and camera/mic/speakers: a large surface for one maintainer | Revisit after M3; re-scope through an ADR if needed | open |
| R-013 | Linux packaging | Creating an evdi node at runtime needs root (`/sys/devices/evdi/add` is `0600 root:root`), but the daemon runs in the user session | Decide in M2: `initial_device_count` plus cleanup, a udev rule, or a privileged helper | open (S1 confirmed the permission; pre-created nodes are usable by the seat user via logind's ACL) |
| R-014 | Protocol | Pairing completes independently on each side: the tablet trusts the host as soon as the user confirms, the host stores the tablet only after `ConfirmPair`. A host crash in between leaves a tablet that can never reconnect (B-009 is the user-visible mitigation) | Decide before v1 whether to add a host-to-tablet confirmation message (wire-format change) or keep the "Pair new host" recovery | open |
| R-015 | Linux display | The KWin GPU-rendering fix is a local patch (`packaging/kwin/`, ADR-0030): it can break on a KWin update and has not been tested on SoC/hybrid systems with a discrete primary GPU | Rebase and re-run spike S7 per KWin release; upstream the patch; test on target hardware | open |
| R-016 | Windows host | `SwDeviceCreate` requires administrator access, but the dashboard and session clients should stay unprivileged. The daemon therefore needs elevation or a separate privileged service/helper that owns the monitor | Decide the privileged host shape before the Windows daemon; keep the security boundary minimal | answered: a small elevated per-session display helper owns the device and ring and hands the daemon duplicated section/event handles over a local pipe; the daemon stays unprivileged (ADR-0034, S9) |
| R-017 | Windows display | IddCx frame delivery costs a staging-texture readback plus a `memcpy` into the shared section per presented frame; CPU and latency at a full-screen 2000x1200@60 desktop on target hardware are unmeasured | Measure on real hardware with full-screen 60 fps content during the Windows daemon integration; move to a GPU-side copy or a D3D11 shared texture if it is too expensive | open (the animated VM desktop delivered 24-31 fps with no seqlock retries, ADR-0033; the helper path added no copy) |
| R-018 | Wi-Fi transport | mDNS discovery and TCP latency, loss and reconnect behavior are unmeasured on a real access point, and many guest/corporate networks block multicast or client-to-client traffic | Validate on the physical tablet with `just cli devices`, the manual `--wifi <addr>` fallback and a DHCP change; add the UDP datagram path only if reliable TCP latency is insufficient | partially validated on the physical tablet 2026-12-13 (DNS-SD discovery, evdi desktop stream, `--no-wifi` + manual address, app/daemon restart, link loss detected in 16 s and reconnect after it); glass-to-glass latency, a long session, a changed DHCP address and automatic re-dial are still unmeasured (ADR-0035) |
| R-019 | Windows input | The elevated helper must inject synthetic pointers in virtual-desktop pixels, but it does not know where Windows placed the IddCx monitor (the driver exposes no EDID, so the display has a generic name), and whether `InjectSyntheticPointerInput` with `PT_PEN`/`PT_TOUCH` reaches normal apps from an elevated process on a non-interactive-priority thread is unmeasured | Spike on Windows hardware before implementing M4's Windows input; the approved design is a synthetic pen plus a synthetic touch device in `libretab-display-host` | open |
