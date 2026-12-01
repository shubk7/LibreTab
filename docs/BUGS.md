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
- Regression test: none, because this is throwaway C spike code that never ships. The real `EvdiBackend` must implement the same request/grab chain; that backend will get a test when it lands.
- Notes: Recorded in `docs/PLATFORMS.md` so the backend design does not repeat it.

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
