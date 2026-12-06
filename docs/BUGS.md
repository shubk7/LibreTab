# Bug Ledger

A ledger of **bugs encountered during development and the fixes applied**. It records what went wrong, why, how it was fixed and how we know it stays fixed.

Not here: open design risks and unknowns (see "Known risks" in [ROADMAP.md](ROADMAP.md)), decisions ([DECISIONS.md](DECISIONS.md)), and environment problems that aren't product bugs (troubleshooting notes in [DEVELOPMENT.md](DEVELOPMENT.md)).

## Rules

- Every real defect in LibreTab's own code or harness gets an entry: found by tests, CI, spikes, review or use.
- IDs are `B-NNN`, numbered in order of discovery, never reused.
- Add the entry when you find the bug. Complete it when you fix it. Add the commit hash in the next commit if you can't know it beforehand.
- A fix needs a regression test, or a stated reason why not.
- Never paste keys, pairing codes or personal data into entries.
- Keep the **index table** current (newest first). Trivial bugs may skip the detail section.

Status values: `open`, `investigating`, `fixed`, `wontfix` (with reason), `duplicate of B-NNN`.

## Index

| ID | Status | Area | Platform | Summary | Fix |
|---|---|---|---|---|---|
| B-001 | fixed | transport | all | `OutgoingQueue::push` requested a keyframe on every video/camera frame even when nothing was dropped | `19eb88f` |
| B-002 | fixed | display (spike) | Linux | The S1 evdi probe only asked for an update from `update_ready`, so it never received one and KWin reported pageflip timeouts | `7341995` |
| B-003 | fixed | testing | Linux | The two evdi integration tests ran in parallel on the same evdi card, so the second test disconnected the first | `7acd686` |
| B-004 | fixed | display | Linux | `EvdiBackend::next_frame` grabbed pixels even when evdi had not granted an update | `7acd686` |
| B-005 | fixed | android | Android | The app read the host key after `confirm()`, so pairing never completed on the tablet | `a021be2` |
| B-006 | fixed | daemon | all | `libretab status` always reported `fake` as the session's display backend | `a021be2` |
| B-007 | fixed | daemon | all | `libretab status` kept showing the session's starting mode after a compositor mode switch | `a021be2` |
| B-008 | fixed | encoding | Linux/NVENC | Recreating the encoder at a new mode crashed the NVENC driver thread | `7bfa371` |
| B-009 | fixed | android | Android | A pairing interrupted after the tablet confirmed left the tablet trusting a host that never stored it, with no way to re-pair from the app | `95c0d03` |
| B-010 | fixed | android | Android | While streaming, the video was a rescaled copy squeezed under the app header and the system bars instead of filling the panel | `65a5bd8` |
| B-011 | fixed | android | Android | The app drew its status text and pairing code in near-black on the dark window, so only the buttons were visible while pairing | `262032b` |
| B-012 | wontfix | display | Linux, KWin 6.8.3 | A mirrored evdi output stops receiving commits when the laptop's mode differs from it in both width and height, freezing the stream until the mode changes again (KWin bug) | n/a |
| B-013 | fixed | gui | Linux (KDE) | The dashboard hardcoded light card colours, so with a dark Plasma scheme its labels, SpinBox values and buttons were white on white and invisible | this commit |
| B-014 | fixed | encoding | Linux | The BGRA→YUV conversion took ~7.4 ms per frame under compositor load, pushing capture+encode to ~15 ms against a 16.7 ms frame budget | this commit |
| B-015 | fixed | android | Android | The tablet's screen switched off mid-stream because the inactivity timeout saw no user interaction | this commit |
| B-016 | fixed | display | Linux | With the evdi module unloaded, connecting a tablet killed the daemon with SIGSEGV inside `libevdi` instead of reporting a missing module | this commit |
| B-017 | fixed | testing | Linux (KDE) | Spike S7's `LD_LIBRARY_PATH` recipe never loaded the patched `libkwin`, so the "patched" CPU run measured stock KWin | `ff71007` |
| B-018 | fixed | display | Linux (KDE), Intel GPU | With the evdi output rendered on the Intel GPU, evdi hands out `ABGR8888` (RGBA byte order) and the capture path rejected it, so the output stayed dead | this commit |
| B-019 | fixed | testing | Linux (KDE) | Spike S7's CPU script reported numbers while KWin had rejected the mirror, because it trusted `kscreen-doctor`'s queued-request success and never read the configuration back | this commit |

## Entries

### B-017: Spike S7's patched run measured stock KWin
- Status: fixed
- Area: testing (spike harness)
- Platform: Linux (KDE), KWin 6.8.3
- Found: 2026-12-06, by spike S7.
- Steps to reproduce: follow the "lighter test" in `packaging/kwin/README.md`: keep `/usr/bin/kwin_wayland`, put the patched `libkwin` in a private directory and set `LD_LIBRARY_PATH` to it in the user unit, then restart the session and run `grep -o '/[^ ]*libkwin[^ ]*' "/proc/$(pgrep -x kwin_wayland)/maps"`.
- Expected: the compositor maps the private patched `libkwin`.
- Actual: it maps `/usr/lib/libkwin.so.6.8.3`. The "patched" CPU figures (21.9%, 24.6% of one core) were indistinguishable from the stock ones (24.3%, 26.1%).
- Evidence: after the restart, `sudo grep ... maps` printed `/usr/lib/libkwin.so.6.8.3`; `getcap /usr/bin/kwin_wayland` reports `cap_sys_nice=ep`.
- Root cause: a file capability makes the kernel set `AT_SECURE` on exec, so glibc runs in secure-execution mode and ignores `LD_LIBRARY_PATH` and `LD_PRELOAD`. The patch lives in `libkwin`, but the loader chooses that library before any of its code runs, so the swap never took effect.
- Fix: `ff71007`, 2026-12-06. Run a private KWin built with the patch and prepend its `bin` directory to the session unit's `PATH`; `kwin_wayland_wrapper` resolves `kwin_wayland` through `PATH`. The private binary has no file capabilities, so it is dumpable and honours environment overrides, and the unit's `LimitRTPRIO=99` still lets it take `SCHED_RR`.
- Regression test: `spikes/s7-kwin-evdi-gpu/measure-cpu.sh` now prints the `libkwin` actually mapped from `/proc/<pid>/maps` (falling back to the start-time heuristic only when maps are unreadable), so a stock run cannot be reported as patched.
- Notes: the patch itself is fine; the selection harness and a nested private-binary run both chose the internal GPU. Related: ADR-0030, spike S7.

### B-018: The evdi capture path rejected the RGBA format the Intel GPU produces
- Status: fixed
- Area: display (evdi capture)
- Platform: Linux (KDE), KWin 6.8.3, Intel iGPU
- Found: 2026-12-06, by spike S7.
- Steps to reproduce: install the patched KWin so the evdi output pairs with the Intel GPU (ADR-0030), load the patched evdi module, then run `libretab-display`'s `evdi_capture` example for a few seconds.
- Expected: frames arrive, as they did with the stock (llvmpipe) compositor.
- Actual: the holder failed with `evdi reported pixel format 0x34324241 (32 bpp), but this backend only handles BGRA8 (AR24/XR24 at 32 bpp)` and the output stayed dead.
- Evidence: that log line; `0x34324241` spells `AB24`; `evdi_modeset.c` advertises `XRGB8888`, `ARGB8888`, `XBGR8888` and `ABGR8888` for the plane. The same example captured 255 frames as soon as the format was accepted.
- Root cause: which of the four 32-bit formats the primary plane ends up with depends on the render device. llvmpipe's path produced `AR24` (BGRA byte order) and the Intel GPU produces `AB24` (RGBA). Userspace only accepted `AR24`/`XR24` and its conversion and PPM writer assumed BGRA.
- Fix: this commit, 2026-12-06. Accept `AB24`/`XB24` as `PixelFormat::Rgba8`, convert either byte order with one const-generic kernel, dispatch on the frame's format in the encoder, and make the capture example honour it. evdi's plane formats are left alone: restricting them in the kernel patch would fix a userspace assumption.
- Regression test: `evdi::tests::parses_rgba_kernel_modes`, `frame::tests::accepts_an_rgba_frame`, `convert::tests::rgba_matches_bgra_after_channel_swap` and `convert::tests::rgba_primary_colours_land_in_the_expected_chroma_quadrants`; verified end to end with a live output (`first frame 2000x1200 Rgba8`, 255 frames in 8 s).
- Notes: ADR-0030 and spike S7. On this hardware the patch is what changes the format, which is why this only showed up now.

### B-019: Spike S7's CPU script reported numbers for a mirror KWin never applied
- Status: fixed
- Area: testing (spike harness)
- Platform: Linux (KDE)
- Found: 2026-12-06, by spike S7.
- Steps to reproduce: leave the session until it locks itself, then run `spikes/s7-kwin-evdi-gpu/run.sh 30` with the evdi output present.
- Expected: the script measures `kwin_wayland` with the evdi output mirrored, or stops with an error.
- Actual: it printed 24.3%/26.1% (stock) and 24.0%/24.7% (patched) of one core. The evdi output was `disabled` the whole time: KWin had rejected the mirror with `EACCES`, and the CPU measured was the lockscreen animation. An earlier 18.6% "patched" sample was taken after the holder had already failed, so it had no live output either.
- Evidence: the journal at the run time shows `drmModeListLessees() failed: Permission denied` and `Applying output configuration failed: EACCESS` next to `kscreenlocker_greet` starting; `kscreen-doctor -o` showed `disabled` for `DVI-I-1`; `loginctl show-session -p LockedHint` was `yes`.
- Root cause: the script trusted `kscreen-doctor`'s exit status, which only reports that a request was queued. It also killed the `cargo run` wrapper instead of the capture process (which could leave a holder alive for its full timeout), started a fresh animation client per window so its startup fell inside the sample, and published one absolute number with no baseline to subtract.
- Fix: this commit, 2026-12-06. Read the configuration back and require `enabled` plus `replication source:<source index>` before sampling; refuse a locked session; build first and run the capture binary directly; start one animation for the whole run; alternate evdi-on and evdi-off windows and report the pairwise difference; print the pixel format and a 2 s frame heartbeat so a dead output cannot look cheap.
- Regression test: the checks live in `spikes/s7-kwin-evdi-gpu/measure-cpu.sh` and abort the run (exercised against a locked session and a rejected configuration). A CPU number itself is not a test.
- Notes: ADR-0030 and spike S7. Also invalidated the stock/patched comparison quoted in B-017.

### B-001: OutgoingQueue::push requested a keyframe on every video/camera frame
- Status: fixed
- Area: transport
- Platform: all
- Found: 2026-11-30, commit `4ad7c67`, by test (`pipeline::tests::skips_unchanged_frames_and_handles_mode_switches`)
- Steps to reproduce: Push a single `Channel::Video` or `Channel::Camera` frame into an empty `OutgoingQueue`, then call `take_keyframe_request()`.
- Expected: `take_keyframe_request()` returns `false` because no frame was dropped.
- Actual: `take_keyframe_request()` returned `true` on every video/camera push, forcing an IDR keyframe on every frame and defeating dirty-rect skipping in `DisplayPipeline`.
- Evidence: `pipeline::tests::skips_unchanged_frames_and_handles_mode_switches` failed on step 2 (`Encoded` instead of `SkippedUnchanged`) because `force_keyframe` was re-armed after step 1.
- Root cause: `OutgoingQueue::push` in `crates/libretab-core/src/outbound.rs` called `self.note_drop(channel_id)` unconditionally after pushing instead of guarding it with `if dropped > 0`.
- Fix: `19eb88f`, 2026-11-30
- Regression test: `crates/libretab-core/src/outbound.rs` (`outbound::tests::no_keyframe_request_when_nothing_was_dropped`)
- Notes: Earlier queue tests only called `take_keyframe_request()` after causing an overflow drop.

### B-002: S1 evdi probe never asked for its first update
- Status: fixed
- Area: display (spike)
- Platform: Linux, KWin 6.8.3 Wayland
- Found: 2026-12-01, spike S1, by observation (`Pageflip timed out! This is a bug in the evdi kernel driver` in the KWin log)
- Steps to reproduce: Run `spikes/s1-evdi/probe.c` as it was before `7341995`: register the buffer, then call `evdi_request_update` only from the `update_ready` handler.
- Expected: `update_ready` fires after each compositor flip and frames are grabbed.
- Actual: No `update_ready` ever arrived, KWin reported pageflip timeouts and the probe captured zero frames.
- Evidence: `spikes/s1-evdi/README.md` (result section); kernel log showed the connector connected and the mode set, but no frames.
- Root cause: evdi expects the client to keep an update request outstanding. The canonical sequence is to request an update after registering the buffer (grabbing immediately if it returns true) and to request the next one right after each grab. Waiting for `update_ready` before ever requesting deadlocks the pipeline.
- Fix: `7341995` (`pump()` in `spikes/s1-evdi/probe.c` keeps a request outstanding and chains the next one after each grab).
- Regression test: none for the throwaway C probe itself. The `EvdiBackend` that grew out of it implements the same request/grab chain, and `just evdi-test` (`crates/libretab-display/tests/evdi_module.rs`) exercises it against the real compositor.
- Notes: Recorded in `docs/PLATFORMS.md` so the backend design does not repeat it.

### B-003: Parallel evdi integration tests stole each other's device
- Status: fixed
- Area: testing
- Platform: Linux, evdi
- Found: 2026-12-01, running the new `EvdiBackend` integration tests
- Steps to reproduce: Run `cargo test -p libretab-display --test evdi_module -- --ignored` with two separate tests that each create an evdi output.
- Expected: Both tests capture frames.
- Actual: No frames arrived, and the kernel logged `evdi_painter_connect: Double connect - replacing ...` followed by a failed disconnect.
- Evidence: `journalctl -k` showed both tests opening `card2` at the same time and the second test's `Drop` disconnecting the device the first test was using.
- Root cause: Rust runs tests in one binary on parallel threads, but evdi nodes are shared kernel resources with one active connection. The tests fought over the same card.
- Fix: `7acd686`, merging the checks into a single test that creates, captures, destroys and re-creates an output sequentially; the test file explains why it has only one test.
- Regression test: `crates/libretab-display/tests/evdi_module.rs` is itself the regression test; it now passes with `just evdi-test`.

### B-004: EvdiBackend grabbed pixels without a granted update
- Status: fixed
- Area: display
- Platform: Linux, evdi
- Found: 2026-12-01, by review of the new backend before committing
- Steps to reproduce: Any `next_frame` iteration in which no update had been granted (for example right after a poll timeout) still called `evdi_grab_pixels`.
- Expected: Grab only when `evdi_request_update` returned `true` or an `update_ready` event arrived, which is the documented contract.
- Actual: `next_frame` grabbed whenever a mode was known, so stale or duplicate frames could be returned and the ioctl ran on every loop iteration.
- Evidence: code review; the API contract is in `docs/details.md` of evdi and in `docs/PLATFORMS.md`.
- Root cause: the request/grab handshake was implicit in `next_frame`'s control flow instead of being modelled, so it was easy to call the grab unconditionally.
- Fix: `7acd686`; `UpdateGate` in `crates/libretab-display/src/evdi.rs` models the handshake, grabbing consumes a grant, and a mode change resets it.
- Regression test: `evdi::tests::gate_requests_only_when_no_update_is_outstanding`, `gate_grants_immediately_when_the_kernel_has_pixels`, `gate_never_requests_without_a_buffer`, `gate_resets_on_mode_change`.

### B-005: The app read the host key after confirming the pairing
- Status: fixed
- Area: android
- Platform: Android (Tab S6 Lite)
- Found: 2026-12-01, first real-device pairing (`LinkException$InvalidArgument: this pairing was already confirmed` in logcat)
- Steps to reproduce: Pair from the host and tap "Codes match" in the app.
- Expected: The session starts and the host key is persisted.
- Actual: `resolvePairing` called `pending.confirm()` (which consumes the pairing) and then `pending.hostKey()`, which threw. The session never started on the tablet and no host key was stored, so the next connect would also have failed.
- Evidence: logcat stack trace at `LinkController.resolvePairing(LinkController.kt:97)`.
- Root cause: API call ordering; `PendingPair` is consumed by `confirm()`, so every other accessor must run first.
- Fix: `a021be2`, reading `hostKey()` before `confirm()` in `LinkController.resolvePairing`.
- Regression test: none on the JVM, because UniFFI-generated classes are final and need the native library. The Rust binding tests already use the correct order (`crates/libretab-android/src/lib.rs`); the Kotlin side was verified on the device, where pairing now completes and the key persists.

### B-006: Status always reported the fake display backend
- Status: fixed
- Area: daemon
- Platform: all
- Found: 2026-12-01, `libretab status` during the first evdi session on the real tablet showed `Stream: fake + h264_nvenc`.
- Root cause: `ActiveSessionInfo.display_backend` was the placeholder `"fake".to_owned()` from before the evdi backend existed.
- Fix: `a021be2`, reporting `display.name()` from the configured `DisplayKind`.
- Regression test: `crates/libretab-daemon/tests/daemon_flow.rs` asserts the session reports `DisplayKind::Fake.name()`.

### B-007: Status kept the session's starting mode after a mode switch
- Status: fixed
- Area: daemon
- Platform: all
- Found: 2026-12-01, after `kscreen-doctor output.DVI-I-1.mode.1920x1080@60` the host and tablet both switched to 1920x1080 but `libretab status` still showed 2000x1200.
- Root cause: `ActiveSessionInfo.active_mode` was written once at session start and never refreshed.
- Fix: `a021be2`; the session loop now copies `pipeline.active_mode()` into the shared session info on every iteration.
- Regression test: none, because changing the mode needs a compositor (the daemon integration test uses `FakeDisplay`). Verified on the real desktop with `kscreen-doctor`.

### B-008: Encoder recreation crashed the NVENC driver thread
- Status: fixed
- Area: encoding
- Platform: Linux, Nvidia NVENC (RTX 4050)
- Found: 2026-12-01, switching the evdi output's mode with `kscreen-doctor` while streaming to the Tab S6 Lite.
- Steps to reproduce: Start an evdi + NVENC session and switch between 2000x1200 and 1920x1080 a few times. `crates/libretab-daemon/examples/evdi_encode_loop.rs` reproduces it without a tablet.
- Expected: The old encoder is flushed, the new one opens, and streaming continues.
- Actual: The daemon died with SIGSEGV after the mode switch.
- Evidence: coredumps for daemon PIDs 90108 and 91796 and for `evdi_encode_loop` PID 106331 show `SEGV_MAPERR` in a `libnvcuvid.so.1` worker thread; the daemon trace reaches `avcodec_send_frame`. The standalone example reproduced the crash with the old ordering and completed cleanly with the fix.
- Root cause: `DisplayPipeline::step` opened the replacement encoder before dropping the old one. The assignment then destroyed the old NVENC session immediately after the new session had been created, leaving two sessions alive during teardown and crashing Nvidia's worker thread. Creating and destroying NVENC sessions must be serialized here.
- Fix: `7bfa371`; `DisplayPipeline` now holds `Option<Box<dyn Encoder>>`, and on a mode change it flushes and drops the old encoder before calling the encoder factory.
- Regression test: `pipeline::tests::mode_switch_drops_the_old_encoder_before_opening_the_new_one` records the old encoder's `Drop` and fails if the factory is called first. The hardware example was also run through repeated mode switches without a crash.
- Notes: This is an ordering fix, not a claim that every NVENC driver race is gone. The example remains as a manual Tier 2 reproducer.

### B-009: Pairing interrupted after the tablet confirmed left a half-paired tablet
- Status: fixed
- Area: android
- Platform: Android
- Found: 2026-12-02, during the glass-to-glass measurement, by manual use.
- Steps to reproduce: Start `libretab pair <serial>`, let the tablet show the code, tap "Codes match" on the tablet, then kill the host CLI (Ctrl-C or a closed terminal) before answering the host's `[y/N]` prompt. Reconnect afterwards.
- Expected: The tablet either treats the pairing as unfinished, or offers an obvious way to pair again.
- Actual: The tablet persists `trusted-host.key` (it confirmed, so it trusts the host), but the daemon never wrote a peer record because it never got `ConfirmPair`. Every later connection makes the tablet send an IK handshake the host cannot decrypt, so both sides log a handshake failure and the tablet never shows the pairing UI again. Clearing app data was the only way out.
- Evidence: Tablet `files/trusted-host.key` present while the daemon's data directory contained only `host.key`; `libretab pair` reported "pairing failed: peer closed the connection" and logcat showed `LibreTab: Handshake failed` from `TabletIdentity.reconnect`.
- Root cause: Pairing completes independently on the two sides. The tablet stores the host as soon as the user confirms, while the host stores the tablet only after the CLI answers the prompt, and there is no message that tells the tablet the host finished. Nothing in the app exposes `pairNewHost()`, so the user cannot reset the trust from the UI.
- Fix: `95c0d03`; the app now shows a "Pair new host" action whenever it is not streaming and no code is on screen, which sets `expectPairing` so the next host connection starts a fresh XX pairing. No protocol change. Verified on the Tab S6 Lite: with the host's peer record removed, `libretab pair` failed with "peer closed the connection"; after tapping "Pair new host" the same command paired and streamed.
- Regression test: manual, as above. A protocol-level symmetric confirmation (host tells the tablet it stored the peer before the tablet persists) would remove the window entirely but changes the wire format, so it is tracked as R-014 rather than fixed here.
- Notes: Also affects any host crash between the tablet's confirmation and `ConfirmPair`. The tablet keeps trusting the old host until it re-pairs, which is the intended behaviour.

### B-010: Streaming video did not fill the tablet screen
- Status: fixed
- Area: android
- Platform: Android
- Found: 2026-12-02, during the glass-to-glass measurement, by review on the real tablet.
- Steps to reproduce: Stream a 1920x1080 or 2000x1200 desktop to the Tab S6 Lite and look at the app.
- Expected: The stream fills the panel, 1:1 when the stream mode matches the tablet's native 2000x1200.
- Actual: The app header, the Android status bar and the nav bar shrank the `SurfaceView` to roughly 2000x950, so `SurfaceFlinger` rescaled and slightly stretched the stream, and the desktop was letterboxed. The measurement photos showed the app chrome and the system bars inside the mirrored area.
- Evidence: `adb exec-out screencap` while streaming showed the header, the status bar and the nav bar around a ~2000x950 video area; `dumpsys` reported the full 2000x1200 panel.
- Root cause: `MainScreen` always composed a status column above the video, and the activity never hid the system bars. For a secondary-display app the video is the whole UI.
- Fix: `65a5bd8`; while streaming, the activity hides the system bars (swipe reveals them), the header is replaced by a small translucent "Disconnect" button over the video, and the back gesture disconnects instead of leaving the app. The `SurfaceView` stays mounted for the activity's lifetime so the decoder is not recreated on state changes.
- Regression test: manual; verified with `adb screencap` that the mirrored desktop fills 2000x1200 with no app or system chrome, and that disconnecting restores the header and the bars.
- Notes: Aspect ratio is still whatever the surface has; a stream whose mode differs from the panel is stretched rather than letterboxed. Worth handling when the host stops always offering the panel's native mode.

### B-011: Pairing screen was black except for the buttons
- Status: fixed
- Area: android
- Platform: Android (Tab S6 Lite, Android 16, targetSdk 35)
- Found: 2026-12-02, by the maintainer while pairing the first time on the real tablet.
- Steps to reproduce: Install the debug APK, open the app, tap **Pair new host**, then run `libretab pair` on the host.
- Expected: the status line, "Compare this code with the host:" and the 6-digit code visible, so the two screens can be compared.
- Actual: the screen was black apart from the **Codes match** and **Reject** buttons; the code and every label were invisible. The code could only be recovered from the host CLI.
- Evidence: `adb exec-out screencap` before and after the fix; logcat showed `Handshake failed / v1=protocol error: handshake failed: input error` when a host with an unknown key tried to reconnect.
- Root cause: the activity uses the platform `Theme.Material.NoActionBar`, whose window background is dark, while Compose's plain `MaterialTheme {}` is the *light* colour scheme. Text therefore used `onBackground` (near-black) on a near-black window; the buttons stayed visible because they paint their own container colour. Separately, targetSdk 35 draws edge-to-edge, so the header sat under the status-bar clock.
- Fix: `262032b`; `LibreTabTheme` (dark colour scheme plus an opaque `Surface` background) in `Theme.kt`, `systemBarsPadding()` on the header, and a failed IK reconnect now reads "Host not trusted / Tap Pair new host, then pair again from the computer" instead of the raw Noise error.
- Regression test: manual, checked with `adb screencap` that the pairing code is visible and matches the CLI. Reason no automated test: the app has no Compose UI test harness (Robolectric or instrumentation) yet, and this defect is about rendered colours, so a plain JVM test cannot see it. Adding that harness is worthwhile before the UI grows.
- Notes: the manifest theme and the Compose theme must agree; the `Surface` keeps rendering correct regardless of the platform window colour.

### B-016: A missing evdi module crashed the daemon instead of reporting it

- Status: fixed
- Area: display
- Platform: Linux
- Found: 2026-12-04, while testing idle-frame duplication after a kernel update left the module unloaded.
- Steps to reproduce: start `libretabd --display evdi` without `evdi.ko` loaded, then connect a tablet.
- Expected: the session fails with the same clear "module is not loaded" message that `libretab doctor` gives.
- Actual: the daemon died with SIGSEGV inside `evdi_open_attached_to`; `libretab connect` then reported "IPC connection closed".
- Evidence: `coredumpctl info` stack: `evdi_open_attached_to` → `EvdiBackend::create_output`; `/sys/module/evdi` was absent.
- Root cause: libevdi 1.15.1's `evdi_open_attached_to` assumes the kernel module's device list exists. `evdi_check_device` returns no available node when the module is missing, then our fallback calls `evdi_open_attached_to(NULL)`, which dereferences the null list. The library does not turn a missing module into an error.
- Fix: this commit. `Lib::open` checks `/sys/module/evdi` before calling into libevdi and returns a `DisplayError` naming the `modprobe`/`insmod` command.
- Regression test: none automated — the failure needs a host without the module loaded, which CI cannot assume either way. The guard is a single existence check before the FFI call; the existing evdi integration tests still run against a loaded module.

### B-015: The tablet's screen turned off during a stream

- Status: fixed
- Area: android
- Platform: Android
- Found: 2026-12-04, by the maintainer while testing long-running streams
- Steps to reproduce: connect the tablet and mirror the desktop; leave the desktop idle for the screen-timeout period.
- Expected: the mirror keeps displaying for as long as the session runs.
- Actual: after the inactivity timeout the tablet dozed and switched the panel off, ending the usable session.
- Evidence: nothing in the app held the screen on; `MainActivity.kt` only hid the system bars when streaming started.
- Root cause: Android turns the screen off after `screen_off_timeout` unless a visible window holds `FLAG_KEEP_SCREEN_ON`; a passive mirror provides no user input, so the timeout fired.
- Fix: this commit. The streaming state now adds `FLAG_KEEP_SCREEN_ON` to the activity window and clears it when the session ends, in the same `LaunchedEffect` that manages the system bars. No permission needed; the flag is window-scoped and released automatically.
- Regression test: none automated — the behavior needs a physical device and a live session. Verified on the Tab S6 Lite over adb: with `screen_off_timeout` set to 15 s, `mWakefulness` stayed `Awake` and the stream kept rendering 25 s into the session (`mUserActivityTimeoutOverrideFromWindowManager=-1`), and after disconnect the tablet dozed again past the same timeout.
- Notes: users who want the old behavior can still switch the screen off with the power button; the flag only suppresses the inactivity timeout.

### B-014: Encoder conversion dominated the frame budget under load

- Status: fixed
- Area: encoding
- Platform: Linux (all hosts; the maths is platform-independent)
- Found: 2026-12-03, on the M1 acceptance run for the patched-evdi 60 fps stream, by per-stage timing (`libretab status` plus a temporary in-encoder probe)
- Steps to reproduce: stream a real desktop at 2000x1200@60 with motion on screen and watch `libretab status`; encode p50 sat at 14-15 ms whenever the compositor was busy, versus ~6.6 ms for the same encoder fed a synthetic frame in isolation.
- Expected: capture + encode + send well inside the 16.7 ms frame budget.
- Actual: ~15 ms serial path; the stream rate then depended entirely on how much slack the compositor had.
- Evidence: probe of the encoder internals under load: `convert ~7.4 ms, send ~2.4 ms` — the CPU-side BGRA→YUV420P pass, not the hardware encoder, was two thirds of the cost. The standalone bench (`crates/libretab-encode/examples/bench_encode.rs`) had hidden this because a warm synthetic frame encodes faster than a freshly captured one.
- Root cause: `convert.rs` walked the 9.6 MB capture buffer three times (once per plane) with scalar per-pixel maths, so passes two and three always read cache-evicted lines.
- Fix: this commit. One pass computes both luma rows and the averaged chroma row per source row pair (3.2 ms including the copy into the ffmpeg frame). A parallel variant (row pairs over up to 8 scoped threads) converted 2 ms faster on its own but stalled the NVENC input upload by ~6 ms — freshly dirtied cache lines from many cores collide with the DMA read — and total encode time went from 5.7 ms to 10.6 ms, so it was dropped. The encoder crate also forbids `unsafe` (workspace lint), so the single pass writes scratch planes that are then copied into ffmpeg's frame with three `copy_from_slice` calls; no plane borrows overlap.
- Regression test: `crates/libretab-encode/src/convert.rs::tests` (values, padded strides, row-pair ownership). The performance claim is not covered by an automated test — timing assertions are flaky in CI — it is recorded with reproduction steps in `docs/bench/2026-12-03-evdi-capture-rate.md` and measurable any time with the `bench_encode` example.
- Notes: measured matrix (threads × load) in the bench doc. Related: ADR-0026 (capture, not encode, limits the stream).

### B-013: Dashboard text was white on white with a dark desktop colour scheme
- Status: fixed
- Area: gui
- Platform: Linux (KDE Plasma, dark colour scheme)
- Found: 2026-12-03, commit `2721871`, by manual (window capture while smoke-testing the settings panel).
- Steps to reproduce: Run `libretab-gui` on a Plasma session using a dark colour scheme (Breeze Dark), with or without the daemon.
- Expected: readable labels, values and buttons in both light and dark schemes.
- Actual: the cards and window stayed light (`#f3f4f6`/`#ffffff`) while the std-widgets text and the Slint StyleMetrics colours followed the dark scheme, so headings were light grey, the SpinBox values were invisible and the buttons looked empty. The session was still usable with a light scheme only.
- Evidence: `spectacle --activewindow` capture before the fix showed empty SpinBoxes and blank buttons on white cards; the same capture after the fix shows dark cards, visible values and normal buttons.
- Root cause: `ui/app.slint` hardcoded a light palette, including `#1f2933` body text, while the Slint widgets derive their foreground from the desktop scheme reported through winit. On a dark desktop the two disagreed.
- Fix: this commit; colours now come from Slint's `Palette` (`background`, `alternate-background`, `foreground`, `border`) and a small `Theme` global supplies light/dark variants for the semantic status, info, error and pairing colours.
- Regression test: none automated. Reason: the repository has no GUI rendering test harness, and the defect is about resolved colours at render time, so a plain Rust test cannot see it. Checked by capturing the active window in the maintainer's dark Plasma session.
- Notes: the same reasoning as B-011 on Android: any fixed palette must agree with the widget style. If the dashboard later ships its own widgets, keep using `Palette` roles rather than literals.

### B-012: Stream freezes when the mirrored laptop changes to a different aspect ratio
- Status: wontfix (KWin bug, not LibreTab code)
- Area: display (compositor interaction)
- Platform: Linux, KWin 6.8.3 Wayland, Plasma 6.8.3
- Found: 2026-12-02, by the maintainer while mirroring the laptop to the tablet.
- Steps to reproduce: mirror eDP-1 (1920x1200) to the evdi output `DVI-I-1` (2000x1200) and stream, then set the laptop to 1920x1080 (or 1280x720).
- Expected: the tablet follows the desktop at the new resolution.
- Actual: the tablet keeps the last frame. `libretab status` shows `captured`/`encoded` frozen while the session stays up. Switching the laptop back to 1920x1200 resumes instantly.
- Evidence: counters sampled either side of the switch; `kscreen-doctor -o` still shows the replica at 2000x1200 with `replication source: 2`; the journal has `kwin_wayland: The main thread was hanging temporarily!` and `Atomic commit failed: EBUSY` at the moment of the switch; the kernel driver marks the full screen dirty on every commit, so minutes with zero grabs prove KWin stopped committing to the output at all. Tried re-arming the evdi update request earlier and grabbing without a grant: neither produces a usable frame.
- Root cause: KWin's replication path stops committing to the replica when the source and replica differ in both width and height; the mode that triggered the stall is never applied to the replica (no `Notifying mode changed` from evdi), and KWin does not retry the stalled commit. LibreTab has no client-side recovery: evdi only delivers pixels after a compositor commit grants an update.
- Fix: none possible in LibreTab. Documented the workaround in `docs/DEVELOPMENT.md`: give the virtual output a mode sharing one dimension with the laptop (or use an extended layout). Candidate for an upstream KDE report.
- Regression test: none; the defect is in the compositor.
- Notes: measured matrix. Works: 1920x1200 or 1600x1200 against 2000x1200 (same height), 1280x720 against 1280x800 (same width). Freezes: 1920x1080 or 1280x720 against 2000x1200 (both differ). Setting the replica to the source's exact mode restores the stream, but KWin drops the mirror relationship when the replica's mode is changed, so it has to be re-applied.

## Entry template

Copy into "Entries" (newest first) and add a row to the index.

```
### B-NNN: Short title
- Status: open | investigating | fixed | wontfix | duplicate of B-NNN
- Area: display | transport | protocol | input | media | android | driver | gui | cli | build | ci | vm-harness
- Platform: Linux (KDE) | Windows 11 | Android | all
- Found: YYYY-MM-DD, commit <hash>, by <test | CI | spike | review | manual>
- Steps to reproduce:
- Expected:
- Actual:
- Evidence: (log path, measurement, test name)
- Root cause:
- Fix: <commit hash or short subject>, YYYY-MM-DD
- Regression test: <path::test_name> (or why none)
- Notes: (follow-ups, related ADR or bug)
```
