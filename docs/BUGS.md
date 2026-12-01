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

## Entries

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
