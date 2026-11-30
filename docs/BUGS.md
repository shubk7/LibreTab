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
| B-001 | fixed | transport | all | `OutgoingQueue::push` requested a keyframe on every video/camera frame even when nothing was dropped | `fix(core): only request keyframe when OutgoingQueue drops a frame` |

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
- Fix: `fix(core): only request keyframe when OutgoingQueue drops a frame` (hash added in next commit), 2026-11-30
- Regression test: `crates/libretab-core/src/outbound.rs` (`outbound::tests::no_keyframe_request_when_nothing_was_dropped`)
- Notes: Earlier queue tests only called `take_keyframe_request()` after causing an overflow drop.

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
