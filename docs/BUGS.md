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
| B-018 | fixed | display | Linux (KDE), Intel GPU | With the evdi output rendered on the Intel GPU, evdi hands out `ABGR8888` (RGBA byte order) and the capture path rejected it, so the output stayed dead | `5fb1bf1` |
| B-019 | fixed | testing | Linux (KDE) | Spike S7's CPU script reported numbers while KWin had rejected the mirror, because it trusted `kscreen-doctor`'s queued-request success and never read the configuration back | `a1b73b2` |
| B-020 | fixed | testing (VM) | Windows 11 | `virt-install` 5.1 rejected the harness's `--features hyperv.*=on` options, so the unattended install never started | this commit |
| B-021 | fixed | testing (VM) | Windows 11 | `qemu:///system` could not open the Windows ISO under `/home`, because the `qemu` user cannot traverse a 0700 home directory | this commit |
| B-022 | fixed | testing (VM) | Windows 11 | The smoke suite's `test_signing` check always passed: `($bcd -match ...).Count` is 1 even when the match is `$false` | this commit |
| B-023 | fixed | testing (VM) | Windows 11 | The unattended install stalled on the interactive product-key page because the answer file's `UserData` lacked a `ProductKey`/`WillShowUI` block | this commit |
| B-024 | fixed | testing (VM) | Windows 11 | Re-running setup failed at `chmod` on the staged ISO because libvirt's security manager had changed its ownership to `libvirt-qemu` | this commit |
| B-025 | fixed | testing (VM) | Windows 11 | The boot-prompt Enter pokes ran for 60 s and a late one pressed Cancel on the setup progress screen, stalling the install at 21% behind a quit dialog | this commit |
| B-026 | fixed | testing (VM) | Windows 11 | The answer file used `<Partition>` instead of `<CreatePartition>`/`<ModifyPartition>`, so Setup ignored `DiskConfiguration` and showed the manual disk screen | this commit |
| B-027 | fixed | testing (VM) | Windows 11 | Provisioning looped `Add-WindowsCapability` in one process, leaving a stale DISM session so every retry failed and sshd never appeared | this commit |
| B-028 | fixed | testing (VM) | Windows 11 | The 16 s boot-prompt poke missed the CD prompt on a cold VM, so Setup never booted and the harness waited 60 minutes for a lease | this commit |
| B-029 | fixed | testing (VM) | Linux host | `awk ... exit` in the lease/disk pipelines closed the pipe early, so `pipefail` killed the harness with SIGPIPE (141) | this commit |
| B-030 | fixed | testing (VM) | Windows 11 | The inbox OpenSSH firewall rule is Private-only and the libvirt NIC is Public, so inbound SSH was dropped | this commit |
| B-031 | fixed | testing (VM) | Windows 11 | `New-Item -Force` on the existing `BitLocker` registry key aborted provisioning with "Cannot delete a subkey tree..." | this commit |
| B-032 | fixed | testing (VM) | Windows 11 | libvirt chowns the UEFI NVRAM to `libvirt-qemu`, so the harness could not copy it for the base image | this commit |
| B-033 | fixed | testing (VM) | Windows 11 | libvirt's default topology was `sockets=4,cores=1`; Windows client uses one socket, so the guest had 1 usable CPU | this commit |
| B-034 | fixed | build | all | `deny.toml` ignored RUSTSEC-2026-0620, which the newer snow/curve25519-dalek no longer triggers, so `cargo deny check` failed on the stale ignore | this commit |
| B-035 | fixed | build | all | `serde_json` 1.0.154 is affected by RUSTSEC-2026-0649 (RawValue built from a `Map` skips JSON validation) | this commit |
| B-036 | fixed | testing (VM) | Windows 11 | The SDK 26100.6901 bundle rejects `/features OptionId.WindowsSoftwareDevelopmentKit` with exit 1001, so the toolchain install aborted | this commit |
| B-039 | fixed | testing (VM) | Windows 11 | The driver projects build with Spectre mitigation, but the Build Tools install had no Spectre runtime libraries, so the S4 build stopped with MSB8040 | this commit |
| B-038 | fixed | testing (VM) | Windows 11 | The WDK installer does not register the `WindowsUserModeDriver10.0` MSBuild toolset for Visual Studio Build Tools, so a successful WDK install still failed the driver build with MSB8020 | this commit |
| B-037 | fixed | testing (VM) | Windows 11 | The toolchain looked for `um\IddCx.h`, but the WDK installs it under `um\iddcx\<version>\`, so a successful WDK install was reported as missing | this commit |
| B-040 | fixed | driver | Windows 11 | `Driver.h` included `iddcx.h` before the WDF headers, so the first build failed on undefined Windows types inside `iddcx.h` | this commit |
| B-041 | wontfix | build | Windows 11 | WDK 26100's InfVerif task looks for `x86\InfVerif.dll`, which the kit does not ship, so every build logs a verification exception | n/a (upstream kit) |
| B-042 | wontfix | driver | Windows 11 | Setupapi logs a WDF schema notice for the `.NT.Wdf` section; the UMDF 2.25 library version is still registered and the device is `OK` | n/a (Windows setupapi notice) |
| B-043 | fixed | driver | Windows 11 | `EvtDeviceD0Entry` never stored the adapter handle, so a second D0 entry would create a duplicate adapter | this commit |
| B-044 | fixed | testing (VM) | Windows 11 | A second driver install failed with pnputil exit 3010 because the bound UMDF DLL cannot be replaced while loaded and old `oemN` packages pile up | this commit |
| B-045 | fixed | driver | Windows 11 | The IddCx stall watchdog terminated the driver host every ~10 s because `AssignSwapChain` accepted the swap chain but never acquired a frame | this commit |
| B-047 | fixed | testing (VM) | Windows 11 | The second Rust-host build failed with LNK1104 because the previous scheduled-task host still had `swdevice.exe` open | this commit |
| B-046 | fixed | testing (VM) | Windows 11 | The display probe scanned `\\.\DISPLAY1`…`8`, but a reinstalled IddCx adapter can enumerate as `DISPLAY9` or higher, so a working display was reported missing | this commit |
| B-048 | fixed | driver | Windows 11 | Host updates could not expose modes outside the monitor's original description: the OS lists only the description/target intersection, and `IddCxMonitorUpdateModes` changes only the target list | this commit |
| B-049 | fixed | driver | Windows 11 | A host that applied modes immediately after `SwDeviceCreate` failed with "control interface is not present" because the device interface is published slightly later | this commit |
| B-050 | fixed | driver | Windows 11 | The first monitor-recreation worker departed the monitor and returned without creating its replacement, so a live mode update removed the display entirely | this commit |
| B-051 | fixed | testing (VM) | Windows 11 | A failing `check-display.ps1` still exited the scheduled task with 0, so the VM harness accepted a bad display | this commit |
| B-052 | fixed | testing (VM) | Windows 11 | The display-check polling compared CRLF over SSH against `267009`/`0`, so a successful probe was reported as "still running" | this commit |
| B-053 | fixed | testing (VM) | Windows 11 | The frame harness captured one frame because the animation script threw before showing its window, leaving the virtual display static | this commit |
| B-054 | fixed | build | Windows 11 | The VM helper stage had no `libretab-display-host.exe` because `cargo build --example` builds only examples of the named package, not its binaries | this commit |
| B-055 | fixed | ipc | Windows 11 | Both named-pipe servers read `GetLastError` after `LocalFree`, so a failed `CreateNamedPipe` could report the wrong error and miss "already running" | this commit |
| B-056 | fixed | cli | Windows 11 | `libretab doctor` ran the Linux-only evdi and DRM checks on Windows, reporting two blocking failures on a correct install instead of checking the IddCx helper | `5a9f6cd` |
| B-057 | fixed | packaging | Windows 11 | The bundle's `install.ps1` treated pnputil's 259 "package already staged, nothing changed" as a failure, so reinstalling over an existing package aborted before registering the helper | `5a9f6cd` |
| B-058 | fixed | ci | windows-latest | The Windows CI job looked for the driver toolset in VS 2022's `v170` directory, but `windows-latest` now installs VS 18, where the WDK 26100 extension does not register it | `8b59999` |
| B-059 | fixed | cli | Windows 11 | `libretabd --help` printed the Linux XDG socket and data-directory defaults on Windows | `f3ccd54` |
| B-060 | fixed | android | Android | The Wi-Fi listener's `ParcelFileDescriptor` wrapper could close the socket descriptor a second time when `dup` failed | this commit |
| B-061 | fixed | tooling | all | The documented `just daemon -- --display evdi` style commands passed a literal `--` to the binary, which rejected it | this commit |
| B-062 | fixed | android | Android | After a session ended, the waiting screen was transparent, so the last decoded frame stayed visible and a disconnected tablet looked like a stalled stream | this commit |
| B-063 | fixed | daemon | all | A session that ended on its own (app killed, network lost) was never reaped, so `status` said idle while `connect` kept answering "already connected" | this commit |
| B-064 | fixed | daemon | all | After a Wi-Fi tablet lost its link, the daemon kept reporting `streaming` indefinitely because the session thread was blocked in a TCP write with no timeout | `f4c7cb3` |
| B-065 | fixed | input | Linux | Input mapping read output geometry from KWin's `supportInformation`, which reports the primary output's rectangle for every screen, so a second output mapped onto the laptop panel | `ff27ed6` |
| B-071 | fixed | input | Linux | Periodic layout and device-assignment work blocked the input reader for about a second, making the pointer stall and jump | this commit |
| B-070 | fixed | tooling / Tier 3 | Linux (KWin 6.8.3) | A temporary KWin script crashed the compositor while moving a test window to the evdi output | `a9d15e3` |
| B-069 | fixed | core / video | all | Captures arriving before a refresh slot were discarded, so motion could still show older repeated pictures instead of the newest frame | `f9e6f52` |
| B-068 | fixed | core / video | Linux (all hosts with idle repeats) | Idle repeats consumed the stream slots during animation, leaving only about 5 fresh frames/s while the tablet still reported 60 decoded frames/s | `6f30af6` |
| B-067 | fixed | android | Android | Pen and hover events read historical index 0 as the current sample, so an event without history failed to send and a real stroke dropped its newest position | `d09b24d` |
| B-066 | fixed | input | Linux | KWin maps a synthetic pen and touchscreen onto one output instead of the logical desktop, so the desktop-spanning projection in ADR-0036 cannot reliably reach the virtual output | `710935b` |

## Entries

### B-071: Compositor maintenance stalled pen input for about a second

- Status: fixed
- Area: input
- Platform: Linux (KWin), session reader thread
- Found: 2026-12-14, while investigating the maintainer's report that the pointer lagged behind motion despite improved video pacing.
- Steps to reproduce: move the pen continuously for longer than 30 seconds with input assigned to the virtual output. The same synchronous path is exercised by `just input-probe --pen-only --at 32767,32767`.
- Expected: motion injection never waits for compositor layout or device-assignment maintenance.
- Actual: `map_point` synchronously ran `kscreen-doctor` and then enumerated every KWin input device with a separate `busctl` process every 30 seconds. The probe took 1.121 s in this environment; one manager query took about 31 ms and roughly two dozen device queries were made per refresh. Input events arriving during that work accumulated and then caught up in a burst.
- Evidence: after moving the work to the worker, temporary daemon instrumentation reported zero input frames over 25 ms during 36 seconds of continuous S Pen swipes, crossing the refresh boundary. The pen still activated `DVI-I-1` from `eDP-1`, confirming that output assignment continued to work.
- Root cause: slow compositor discovery was on the same thread that decoded and injected motion. Holding the layout in the sink also made a naive background refresh risk blocking on its mutex during the query.
- Fix: a dedicated `libretab-input-mapping` worker owns periodic refresh and assignment. It clones the cached `OutputMapping`, runs `kscreen-doctor` and D-Bus calls without the mapping lock, and publishes a successful result by replacement. `map_point` now performs only the cached availability check and coordinate pass-through. The worker retries every 2 seconds until assigned, then every 30 seconds, and is stopped and joined during session teardown.
- Regression test: no automated test; reproducing the stall requires live KWin, `/dev/uinput` and subprocess timing. Hardware validation used a 25 ms slow-frame warning around `apply_input_frame`, removed after the run. The existing 23 input unit tests still pass.

### B-070: The temporary window-move script crashed KWin

- Status: fixed (the hazardous call was removed from the test procedure)
- Area: tooling / Tier 3 hardware testing
- Platform: Linux, patched KWin 6.8.3, evdi output
- Found: 2026-12-14, while preparing a full-screen animation for the B-069 measurements.
- Steps to reproduce: call `workspace.sendClientToScreen(window, workspace.screens[1])` from a temporary KWin script for a window being moved to the evdi output.
- Expected: the window changes output and KWin continues running.
- Actual: KWin segfaulted and restarted; `coredumpctl` shows `LogicalOutput::geometry()` at the top, called through `Workspace::clientArea` and `Window::sendToOutput` from the scripting wrapper. This invalidated that round of streaming measurements and restored the evdi output as a mirror.
- Root cause: the scripting call passed an output object into a KWin path that dereferenced an invalid output pointer. The exact upstream lifetime bug was not investigated; LibreTab product code does not call this API.
- Fix: do not use that scripting API in the hardware procedure. `SDL_VIDEO_FULLSCREEN_DISPLAY=1 ffplay -fs` places the synthetic source on the desired output directly, and `kscreen-doctor` remains available for mirror-based tests. The safe commands are now in `docs/TESTING.md`.
- Regression test: none — this was a temporary harness script and a compositor crash, not shipped LibreTab code. Prevention is the documented removal of the hazardous call rather than an automated test that could crash the dev session.

### B-069: Early captures were discarded instead of shown at the next refresh

- Status: fixed
- Area: core / video pipeline
- Platform: all display backends; reproduced on Linux with evdi
- Found: 2026-12-14, when the maintainer reported that motion still felt damage-driven after B-068.
- Steps to reproduce: capture a dirty frame just before a 60 Hz slot, then let the backend time out at that slot. On hardware, also play a 30 fps source and compare new-frame and repeat counters.
- Expected: the newest early capture is presented at the next slot; a 30 Hz source gets 30 new frames and 30 repeats per second, and a fast source gets the newest picture at every 60 Hz slot.
- Actual: the early frame was dropped. B-068's timestamp rule could delay a repeat, but it could not present the skipped pixels, so an older encoded picture could still be repeated and motion remained uneven.
- Evidence: the new regression test initially returned `Idle`, not `Encoded`, at the slot. After the fix, two early captures are submitted and the encoded packet contains the second capture's marker pixel. On the tablet, a 120 fps test source produced 655 captures and 600 new frames with zero repeats over 10 seconds; a 30 fps source produced 301 captures, 299 new frames and 301 repeats; stopping the source produced 300 repeats and no new frames in 5 seconds. Decoder input-to-output latency was about 14-17 ms in these runs.
- Root cause: the cadence gate only decided whether to encode a capture immediately. An early capture was discarded, and the timestamp-only B-068 state could not recover it when the slot arrived.
- Fix: retain the newest early capture in one `PendingFrame`. Its allocation is reused at the same mode, a newer capture replaces it, a direct capture at the slot wins over it, and a mode change drops it. At each slot the pipeline encodes that retained picture; only when no new picture exists does it call `encode_last`. The queue remains bounded at one frame and the wire format is unchanged.
- Regression test: `crates/libretab-core/src/pipeline.rs::tests::an_early_capture_is_shown_at_the_next_slot` verifies both the slot outcome and that the newer of two early captures is encoded. `moving_content_is_not_starved_by_idle_repeats` covers 65 Hz, `thirty_hz_content_is_sampled_at_every_other_slot` covers 30 Hz, and the existing static-repeat and forced-keyframe tests cover idle and recovery behavior.

### B-068: Idle repeats starved moving content down to about 5 fresh frames/s

- Status: fixed
- Area: core / video pipeline
- Platform: reproduced on Linux with evdi; the faulty scheduler is shared, so any backend using `duplicate_idle_frames` was affected
- Found: 2026-12-14, after the maintainer reported a persistently laggy tablet over both Wi-Fi and ADB.
- Steps to reproduce: enable `duplicate_idle_frames`, put continuously changing content on the virtual output (the `spikes/s3-android-decode/latency-clock.html` page works), and sample `libretab status` over 10 seconds.
- Expected: a 60 Hz animation produces close to 60 newly encoded frames per second; idle repeats only fill slots with no new content.
- Actual: over one 10-second sample the host captured 650 frames but encoded only 47 new frames and repeated 553, with 603 cadence skips. The tablet nevertheless reported 60 decoded frames/s because repeats are ordinary coded frames, so its counter hid the problem.
- Evidence: after the fix, the same animated page produced 646 captures, 591 new frames and only 9 repeats in 10 seconds (the remaining cadence skips are the expected 65-to-60 Hz sampling). After minimizing the page, a 5-second sample produced no new frames and 301 repeats, confirming that a static screen still gets its 60 Hz signal.
- Root cause: the capture wait ended at the next stream slot. If no capture arrived exactly then, `encode_last` emitted a repeat and advanced the cadence. The next real capture was then before the new slot and was discarded as early; at the following slot another repeat won instead. This phase-locked the pipeline into mostly repeats during continuous motion.
- Fix: remember the last dirty capture. A repeat is now due at the later of the next stream slot and one frame interval after that capture, and a pending keyframe can still force an immediate repeat. Active content therefore gets its slots, while a genuinely idle screen continues to repeat at the stream rate.
- Regression test: `crates/libretab-core/src/pipeline.rs::tests::moving_content_is_not_starved_by_idle_repeats`, a deterministic 65 Hz capture polled every millisecond with idle repeats enabled. Before the fix it produced 11 fresh frames and 110 repeats in two simulated seconds; the test requires 110-130 fresh frames and at most two repeats. Existing tests for static repeats, fresh content at a slot, and off-cadence keyframe recovery still pass.
- Follow-up: B-069 replaced the timestamp-only rule with a retained latest-frame buffer after hardware testing showed that delaying a repeat was not enough to preserve the early picture.

### B-067: Pen and hover events never reached the host from the app

- Status: fixed
- Area: input (Android)
- Platform: Android, Tab S6 Lite, app over ADB
- Found: 2026-12-14, M4 hardware validation, driving the app's pen path with `adb shell input stylus motionevent` instead of the S Pen.
- Steps to reproduce: start a session, then `adb shell input stylus motionevent DOWN 1000 600` followed by `UP`; watch logcat.
- Expected: a pen frame with the current position plus any historical samples, and the host switching to the virtual output.
- Actual: `W LibreTab: pen send failed: historyPos 0 out of range for MotionEvent {... toolType[0]=STYLUS ...}`; nothing reached the host. With a real S Pen every event carries 4-8 historical samples, so the send succeeded, but the "current" sample was read as `getHistoricalX(0, 0)` — the oldest sample — while `history()` sent it a second time and dropped the newest position.
- Evidence: the logcat warning; `MotionEvent.getHistorical*(0, pos)` throws once `pos >= historySize`, and the shell's stylus events have `historySize == 0`. After the fix the same command is accepted (the daemon logged `phase=Down x=32768 y=32768 tool=Pen` for a 1000,600 tap on a 2000x1200 view) and `org.kde.KWin.activeOutputName` changed from `eDP-1` to `DVI-I-1`.
- Root cause: `InputSender.sendPen` and `sendHover` passed `0` to `penSample` where the function documents `-1` as "current"; the current position was therefore looked up in the history array. Only the history loop's `0` was correct.
- Fix: `penSample` takes `history: Int?`; the current calls pass `null` and the history loop passes an index.
- Regression test: none automated — `MotionEvent` only exists on a device and the app has no instrumented test harness or emulator yet (R-008). The Tier 3 check is `adb shell input stylus motionevent DOWN/MOVE/UP <x> <y>` in a live session: logcat must show no "pen send failed" and the host's `activeOutputName` must become `DVI-I-1`. The shell does not set pressure, tilt or distance, so those fields still need the real S Pen.
- Notes: the same command is a useful stand-in for the S Pen's positions at the app boundary, which is how the bug was found.

### B-066: KWin maps a synthetic pen and touchscreen onto one output, not the desktop

- Status: fixed
- Area: input
- Platform: Linux (KDE), KWin 6.8.3, evdi `DVI-I-1` beside `eDP-1`
- Found: 2026-12-14, hardware validation of M4 with a live tablet session and `just input-probe`.
- Steps to reproduce: enable the virtual output (`kscreen-doctor output.DVI-I-1.enable output.DVI-I-1.mirror.none output.DVI-I-1.position.1746,0`), then inject a tap with `just input-probe --gesture --touch-only` or `--pen-only` and watch which window becomes active (a KWin script prints `workspace.activeWindow`), since the pointer neither moves for touch nor for a tablet tool.
- Expected: per ADR-0036 the device spans the logical desktop and the sink projects the output rectangle into it, so a contact at tablet `0.458,0.458` lands on the virtual output at `2662,549`.
- Actual: with the virtual output at `1746,0 2000x1200`, a touch tap at that position activated a window on the laptop panel, not the window on the virtual output; tablet taps likewise never reach the virtual output unless it is the *active* output.
- Evidence: a plain absolute pointer device (`ABS_X`/`ABS_Y`, no `BTN_TOOL_PEN`, no `INPUT_PROP_DIRECT`) does span the desktop — `38000,24000` of `65535` lands at `2172,439` on a `3746x1200` desktop, matching the workspace projection exactly. Upstream KWin 6.8 (`src/backends/libinput/connection.cpp`) maps tablet tools through `tabletToolPosition()`: the workspace is used only when `MapToWorkspace` is set, which defaults to `false` (`defaultMapToWorkspace()` in `src/backends/libinput/device.h`), otherwise the device's output is used and, with none assigned, the *active* output. Touch always uses `device->output()`, chosen by `Connection::applyScreenToDevice()` from the output UUID, the output name, a physical-size match, the internal output, or finally the first output; our device reports `655x655 mm`, so it is bound to the internal panel.
- Root cause: LibreTab assumes one absolute device spanning the logical desktop. KWin instead assigns every tablet/touch device to a single output; with no per-device mapping the pen follows whichever output is active and the touchscreen is bound to the laptop panel.
- Fix: both devices are now assigned to the virtual output, and the desktop projection is gone. KWin exports each input device as `/org/kde/KWin/InputDevice/<sysname>` with a writable `outputName` property — the switch the Input Devices KCM uses — and setting it applies immediately and makes KWin persist the output UUID in `kcminputrc`. `crates/libretab-input/src/kwin.rs` finds our devices by name, vendor and product on that interface through `busctl --user` and sets `outputName`; `crates/libretab-input/src/layout.rs` still reads `kscreen-doctor --json` but only to know whether the output is enabled, and passes tablet coordinates through unchanged, because the compositor now does the scaling. Writing `kcminputrc` from outside does **not** work: KWin caches the config and reads it only when it adds a device, and neither `KGlobalSettings.notifyChange` nor `org.kde.KWin.reconfigure` applies a runtime edit (measured, so that route is not an option).
- Regression test: `crates/libretab-input/src/kwin.rs::tests::{parses_the_sysname_list, parses_an_identity_reply, a_reply_without_all_three_fields_is_rejected, a_device_is_matched_by_name_and_ids}` cover the lookup and the `busctl` reply parsing; the Tier 3 manual check confirms the effect on real hardware — with a window on `eDP-1` active, injecting into the probe's pen or touchscreen makes `qdbus6 org.kde.KWin /KWin activeOutputName` report `DVI-I-1`. The daemon re-asserts the assignment on every layout refresh because a recreated output gets a new UUID and loses it.
- Notes: also observed while testing — a recreated evdi output can be restored from `kwinoutputconfig.json` as a **replica** of `eDP-1`, and `kscreen-doctor -j` still reports it enabled at `1746,0` with `replicationSource` set, while KWin has a single screen and no input can reach it. `kscreen-doctor output.DVI-I-1.mirror.none output.DVI-I-1.position.1746,0` clears it. KWin also does not auto-enable a recreated output, which is exactly what the daemon's "virtual output is not in the compositor layout yet" warning reports.

### B-065: Input mapping trusted KWin's per-screen geometry, which is wrong for a second output

- Status: fixed
- Area: input
- Platform: Linux (KDE), KWin and Plasma 6.8.3, two outputs (eDP-1 plus the evdi `DVI-I-1`)
- Found: 2026-12-14, hardware validation of M4 with `just input-probe` and the evdi output enabled next to the laptop panel.
- Steps to reproduce: load the evdi module, run `just input-probe` with two outputs enabled, and compare the rectangle it reports with `kscreen-doctor -o`.
- Expected: `DVI-I-1` maps to its own rectangle, `1746,0 2000x1200`.
- Actual: the mapping reported `DVI-I-1` at `0,0 1745x1091` — the laptop panel's rectangle. Both screens ended up with the primary's geometry, so every tablet contact would have been projected into the primary output.
- Evidence: `gdbus call ... org.kde.KWin.supportInformation` prints `Geometry: 0,0,1745x1091` and `Scale: 1.1` for *both* `eDP-1` and `DVI-I-1`, while name and refresh rate differ per screen and `kscreen-doctor --json` reports the real layout (`DVI-I-1` `pos 1746,0`, `size 2000x1200`, `scale 1`; `eDP-1` `pos 0,0`, `size 1746x1091`, `scale 1.1`). After the fix the probe prints `geometry: x=1746 y=0 2000x1200`.
- Root cause: KWin 6.8.3 prints the primary output's `Geometry` and `Scale` on every screen's block of `supportInformation`; only the name and refresh rate are per screen. `layout::query_screens` had been built on that text because spike S11 claimed `kscreen-doctor --json` has modes but no positions — that is wrong for this kscreen version; the JSON has `pos` and `size` per output.
- Fix: `query_screens` now runs `kscreen-doctor --json` and reads `pos`/`size` per output (`serde_json` added to `libretab-input`); the KWin text parser and the `gdbus`/`qdbus` fallbacks are gone, so a missing `kscreen-doctor` falls back to the configured rectangle instead of silently misplacing input.
- Regression test: `crates/libretab-input/src/layout.rs::tests::the_second_output_maps_into_the_desktop_bounding_box` (a real two-output document must keep the laptop panel and the virtual output disjoint), plus `parses_every_output_with_its_position`, `a_warning_before_the_document_is_skipped` and `an_unknown_schema_is_an_error_not_a_guess`.
- Notes: the geometry source is verified against the real compositor; whether the injected pointer lands on the virtual output is still unverified end to end (it needs the tablet session, or `libinput debug-events` as root, to observe). Upstream candidate: the KWin `supportInformation` geometry line, if it is not intentional.

### B-064: A vanished Wi-Fi peer left the daemon "streaming" forever
- Status: fixed
- Area: daemon / session lifecycle
- Platform: all (seen on Android over Wi-Fi; TCP-wide)
- Found: 2026-12-13, on the Tab S6 Lite DHCP/network-loss test (`svc wifi disable` while streaming).
- Steps to reproduce: stream over `wifi:<addr>`, turn the tablet's Wi-Fi off, and poll `libretab status`.
- Expected: the daemon notices the dead peer after a few seconds, returns to idle and accepts a new connection.
- Actual: `libretab status` kept reporting `streaming` (beyond 20 s) with the pipeline counters frozen; only `libretab disconnect` or a daemon restart recovered, and the stale mDNS row stayed listed meanwhile. B-063's reaper never ran because the session thread never ended.
- Evidence: with the fix, `wifi disabled -> status idle` took 16.1 s on the tablet (log: `session ended err=video write failed: ... Resource temporarily unavailable (os error 11)`). Without the fix the new test is still `streaming` after 60 s, because the kernel keeps retransmitting for `tcp_retries2` (minutes).
- Root cause: handshake timeouts were cleared to `None` before the session started, so a blocking `write` on a peer that vanished without a FIN (radio off, out of range, asleep) waited for the kernel's retransmission timeout. Until it expired nothing noticed the peer was gone.
- Fix: `f4c7cb3`. The session socket gets a 5 s write timeout and TCP keepalive (10 s idle, 2 s interval) in `configure_session_socket`, replacing `clear_timeouts`. The read side stays blocking, so a quiet control channel is unaffected; a timed-out write ends the session, which B-063's reaper then collects. Keepalive covers a static screen with `duplicate_idle_frames = false`, where no writes would trip the timeout.
- Regression test: `crates/libretab-daemon/tests/daemon_flow.rs::daemon_ends_a_session_when_the_peer_stops_reading` (a simulated tablet stops reading with a 4 KiB receive buffer so the host's buffers fill fast; the daemon must be idle within 60 s, then reconnect succeeds). Fails without the write timeout.
- Notes: the bound is 5 s per write, not per frame budget: writes only block once the socket buffer is full, and video is dropped-oldest before that. The tablet side already ends its session on a receive error (`LinkController.receiveLoop` -> "Receive failed"); only the host hung. Follow-up: automatic re-dial after the timeout is still manual (`libretab connect`), tracked in R-018.

### B-063: A session that ended by itself was never reaped
- Status: fixed
- Area: daemon / session lifecycle
- Platform: all
- Found: 2026-12-13, during the Wi-Fi hardware test after reinstalling the tablet app.
- Steps to reproduce: start a stream, kill the tablet app (or lose the link) without an IPC `disconnect`, keep the daemon running, then run `libretab connect` again.
- Expected: the daemon notices the session ended and starts a new one.
- Actual: `libretab status` reported `idle`, but `connect` answered `already connected; disconnect first`, and `pair` answered `a session is active`; only `disconnect` or a daemon restart cleared it.
- Evidence: reproduced live after `adb install` restarted the app and in the new `daemon_reaps_a_session_that_ends_by_itself` test, which fails with that exact message without the fix.
- Root cause: the session thread cleared the shared connection state when it ended, but the `SessionControl` handle lived in the single-threaded IPC loop and was only taken by `disconnect`, `shutdown` or `unpair`.
- Fix: the session thread sets a `done` flag as its last action and `Daemon::dispatch` reaps a finished session before handling any request.
- Regression test: `crates/libretab-daemon/tests/daemon_flow.rs::daemon_reaps_a_session_that_ends_by_itself`.

### B-062: The waiting screen showed the last decoded frame through it
- Status: fixed
- Area: android / UI
- Platform: Android
- Found: 2026-12-13, when the host daemon was killed during the Wi-Fi hardware test and the tablet kept showing the last mirrored desktop under the waiting text.
- Steps to reproduce: stream to the tablet, then stop the host daemon (or close the link) without pressing Disconnect on the tablet.
- Expected: the waiting screen is opaque and clearly says the session ended.
- Actual: the SurfaceView keeps its last decoded frame, and the waiting Column had no backdrop, so the frozen desktop stayed visible behind "Disconnected" and "Pair new host".
- Evidence: two screenshots taken minutes apart after the daemon was killed were pixel-identical, with the host's Spotify window still visible behind the status text.
- Root cause: the video surface is mounted for the activity's lifetime (by design, to avoid recreating the decoder) and Compose draws above it; the idle branch only drew a transparent Column.
- Fix: the idle branch fills the screen with `colorScheme.background`, covering the stale surface.
- Regression test: none. The defect is in Compose layout over a SurfaceView and the Android tests are JVM-only; the change is declarative and the hardware check is a screenshot after the host stops.

### B-061: Documented `just` commands passed a literal `--` to the binary
- Status: fixed
- Area: tooling / docs
- Platform: all
- Found: 2026-12-13, while starting the daemon with the evdi backend for the Wi-Fi hardware test.
- Steps to reproduce: `just daemon -- --display evdi`, exactly as `docs/DEVELOPMENT.md` and `packaging/evdi/README.md` showed it.
- Expected: the daemon starts with the evdi backend.
- Actual: `libretabd: unknown argument "--"` and exit status 1.
- Evidence: the first evdi attempt printed `unknown argument "--"`; the same command without `--` started normally.
- Root cause: for a recipe with `*args`, `just` passes every argument after the recipe name through, including a leading `--`; only `just`'s own options may precede the recipe name. The docs described the older "arguments after `--`" habit.
- Fix: the docs pass arguments directly (`just daemon --display evdi`); `scripts/check-docs.sh` fails `just lint` if the pattern comes back.
- Regression test: `just lint` runs `scripts/check-docs.sh`.

### B-060: A failed socket duplication could close the Wi-Fi descriptor twice
- Status: fixed
- Area: android / Wi-Fi transport
- Platform: Android
- Found: 2026-12-11, by review of the new Wi-Fi listener before its first commit.
- Steps to reproduce: make `ParcelFileDescriptor.dup` throw (for example by exhausting descriptors) while accepting a Wi-Fi connection.
- Expected: the accepted socket is closed once and no stale descriptor number remains in a `ParcelFileDescriptor` that a finalizer could close later.
- Actual: the wrapper around the socket's own descriptor was left attached when `dup` threw; the `finally` closed the Java `Socket`, and the wrapper could later close the same descriptor number after it had been reused.
- Evidence: code inspection; the failure path is not exercised by the JVM unit tests.
- Root cause: `ParcelFileDescriptor.fromSocket` borrows the socket's descriptor instead of duplicating it, and only the success path detached it.
- Fix: detach the borrowed wrapper in a `finally`, so the `Socket` remains the single owner on every path; only the duplicate is handed to Rust.
- Regression test: none. The descriptor hand-off needs a real Android runtime and socket, and the JVM tests do not exercise `ParcelFileDescriptor`; the ownership rule is documented in `WifiListener.handOver`.
- Notes: same borrow/duplicate rule as the existing ADB local socket path, which duplicates before detaching.

### B-058: The Windows CI toolchain assumed Visual Studio 2022 on windows-latest
- Status: fixed
- Area: ci / driver build
- Platform: GitHub `windows-latest` runner
- Found: 2026-12-09, the first run of the new `Windows (IddCx driver and bundle)` job (run 48305210151).
- Steps to reproduce: run `scripts/windows/ci-toolchain.ps1` on `windows-latest`.
- Expected: the 26100 WDK install leaves a usable `WindowsUserModeDriver10.0` toolset.
- Actual: the WDK installed and `IddCx.h` appeared, but the script failed with "driver toolchain is incomplete: ...\Microsoft Visual Studio\18\Enterprise\MSBuild\Microsoft\VC\v170\...\WindowsUserModeDriver10.0 is missing after the kit install".
- Evidence: the failed step's log names `C:\Program Files\Microsoft Visual Studio\18\Enterprise`.
- Root cause: `windows-latest` moved to Visual Studio 18. The WDK 26100 VS extension registers the driver toolset for Visual Studio 2022 only, and the script also hardcoded VS 2022's `v170` VC directory.
- Fix: the job runs on `windows-2022`, the toolchain script selects VS 2022 through vswhere's `-version '[17.0,18.0)'` and discovers the VC directory instead of assuming `v170`, and `build-driver.ps1` prefers VS 2022's MSBuild before falling back to any version.
- Regression test: the CI job itself; it fails if the toolset is not registered.

### B-057: Reinstalling the bundle failed on pnputil's "nothing changed" code
- Status: fixed
- Area: packaging / Windows display
- Platform: Windows 11
- Found: 2026-12-09, the first `just vm-driver win11 installer` run.
- Steps to reproduce: run the bundle's `install.ps1 -TrustTestCertificate` on a machine where the LibreTab driver package is already staged (or where no matching device exists yet).
- Expected: the install continues, registers the helper logon task and starts it.
- Actual: `pnputil /add-driver ... /install` printed "Driver package is up-to-date on device" and exited 259; `install.ps1` threw "pnputil failed to install ... (exit 259)" and never registered the task.
- Evidence: the elevated task output in `%TEMP%\libretab-install.out` from the VM `installer` stage.
- Root cause: 259 is `ERROR_NO_MORE_ITEMS`, which pnputil uses when the package is already up to date or no device matches. The script treated every non-zero code except 3010 as fatal.
- Fix: `packaging/windows/install.ps1` accepts 259 with a comment: a first install has no device until `libretab-display-host` calls `SwDeviceCreate`, and PnP binds the staged package then.
- Regression test: `just vm-driver win11 installer` runs the bundle's install and uninstall scripts against a VM that already has the test driver staged.

### B-056: Windows doctor reported Linux display failures and never checked the helper
- Status: fixed
- Area: cli / Windows display
- Platform: Windows 11
- Found: 2026-12-09, while planning the daemon-side display verification after the Windows dashboard landed.
- Steps to reproduce: run `libretab doctor` on Windows with the driver installed and the display helper running.
- Expected: the helper and its frame ring are probed, as the daemon would; the evdi, DRM, session and compositor checks do not apply.
- Actual: `doctor` unconditionally ran `evdi_module_check`, `evdi_add_check` and `drm_check` against `/sys` and `/dev/dri`, so it reported "evdi module" and "DRM devices" as FAIL on a healthy Windows host; `libevdi` was a generic warning; and the display path was never checked.
- Evidence: `collect` built the same check list on every platform; the non-Windows `libevdi_check` stub warned "not used on this platform".
- Root cause: the check list was written for Linux and platform-gated only individual helpers, not the list itself.
- Fix: `crates/libretab-cli/src/doctor.rs` has separate `collect` functions. Windows probes `\\.\pipe\LibreTabDisplayHost` with the daemon's own `HelperClient`, reports the ring geometry and generation (or "monitor idle"), and fails with the command to start when the helper is missing. Session, compositor, evdi and DRM checks are `#[cfg(unix)]`.
- Regression test: `just vm-driver win11 helper` runs `libretab doctor` after the capture and fails unless it reports the display helper as healthy at 2000x1200. A unit test cannot create the helper pipe; the VM stage covers the real path.
- Notes: doctor still treats a missing helper as blocking, matching evdi's missing module on Linux, because no session can start a display without it.

### B-055: A failed pipe creation could report the wrong Windows error
- Status: fixed
- Area: ipc / driver
- Platform: Windows 11
- Found: 2026-12-09, review of the new named-pipe listener; the same pattern already existed in the display helper.
- Steps to reproduce: make `CreateNamedPipeW` fail (for example start a second `libretabd`, or pass a bad DACL) and inspect the reported error.
- Expected: the error from `CreateNamedPipeW`, so a name collision becomes "daemon is already running" and a DACL failure names the real code.
- Actual: both servers called `LocalFree` on the security descriptor before reading `GetLastError`. A succeeding `LocalFree` is allowed to change the thread's last-error value, so the reported code (and the `AlreadyRunning` decision) was not guaranteed to match the failed call.
- Evidence: code review; the new `ipc` VM stage asserts the "already running" message, which exercises the collision path.
- Root cause: the Win32 contract only promises `GetLastError` until the next call that sets it; freeing the descriptor is another call in between.
- Fix: `crates/libretab-core/src/ipc_windows.rs` and `crates/libretab-display-host/src/server.rs` capture the error immediately after `CreateNamedPipeW` and free the descriptor afterwards.
- Regression test: `just vm-driver win11 ipc` checks that a second daemon over the same pipe is rejected with the `already running` message.
- Notes: only affects diagnostics and the collision classification, not the security of a successful instance.

### B-054: The helper stage had no helper binary to start
- Status: fixed
- Area: build / VM harness
- Platform: Windows 11 guest
- Found: 2026-12-09, the first `just vm-driver win11 helper` run.
- Steps to reproduce: build the workspace with the old recipe (`cargo build --release -p libretab-display --example swdevice --example display_client`) and start `C:\libretab-host\target\release\libretab-display-host.exe`.
- Expected: the helper binary exists because the workspace package is a dependency of the build.
- Actual: the scheduled task started, `C:\libretab-helper.log` stayed empty and the harness reported "the display helper did not start"; the release directory contained `examples\display_client.exe` but no `libretab-display-host.exe`.
- Evidence: `Get-ChildItem C:\libretab-host\target\release` after the build; the scheduled task reached `Running` with no matching process because PowerShell failed to resolve the executable path.
- Root cause: `cargo build --example X` only builds example targets of the selected package (and its dependencies as libraries). It does not build the binaries of other workspace members, so `libretab-display-host` was never compiled into the guest.
- Fix: `scripts/vm/driver.sh` now also runs `cargo build --release -p libretab-display-host`; CI checks the same package for the Windows target.
- Regression test: `just vm-driver win11 helper` starts the helper, captures 120+ frames through the limited client at 2000x1200 and re-attaches across a live switch to 1920x1080.

### B-053: The frame harness captured one frame because the animation window never appeared
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-09, the first `frames` runs after the shared-ring transport landed.
- Symptom: `swdevice --capture` reported 1-2 frames over 5-10 s while the driver's `drop_count` climbed and `publish_count` barely moved, even though the display was extended at 2000x1200@60.
- Evidence: a screenshot of the 2000x1200 region was empty, and running `animate-desktop.ps1` directly with its output captured produced `Method invocation failed because [System.Object[]] does not contain a method named 'op_Addition'`. No animation window existed on either display.
- Root cause: the script's window placement combined the `Screen` collection with integers, so PowerShell tried to add an array and the script threw before `Application::Run`. With no window, the desktop never changed: IddCx re-presents the same `PresentationFrameNumber` with no dirty regions, and the driver correctly skips those (ADR-0033), so only the first frame was ever published.
- Fix: rewrote `animate-desktop.ps1` with explicit `[int]` casts, a `TopMost` form placed on the 2000x1200 screen, a 16 ms timer that moves a panel, and `Application::Run`. The `frames` stage now also fails unless it sees at least 20 frames and two distinct sampled frames, so a silent animation is a failure instead of a pass with one frame.
- Regression test: `just vm-driver win11 frames` captures 120+ frames at the expected size with changing content, then repeats after a live switch to 1920x1080@60.

### B-052: The VM display check reported a successful probe as still running
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-09, the first `just vm-driver win11 check` after adding live mode updates.
- Symptom: the probe printed `RESULT: … advertises exactly the expected 3 modes` and `RESULT: … is now 2000x1200@60`, but `driver.sh` failed with `display check failed (task exit 267009)`.
- Evidence: querying the task a moment later showed `State=Ready`, `LastTaskResult=0`, and `C:\check-display.out` had finished about 3 seconds after the run started.
- Root cause: PowerShell writes CRLF over the SSH pipe, so `result=$(ssh_guest …)` kept a trailing `\r`. The loop compared that against `267009`, broke immediately, and treated the running sentinel as the final result.
- Fix: the shared `wait_scheduled_task` helper strips `\r\n` and keeps polling while the result is `267009` (running) or `267011` (not yet run), this commit.
- Regression test: `just vm-driver win11 check` in its default and live-update forms both exit 0.

### B-051: A failed display probe exited the scheduled task with success
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-09, while adding the live mode-update checks.
- Symptom: `check-display.ps1` exited 1 on a bad mode list, but the scheduled task's `LastTaskResult` was 0, so the harness accepted the failure.
- Root cause: the generated wrapper called `& 'C:\libretab-check-display.ps1' …`. `exit` inside a script invoked with `&` ends only that script; the wrapper then fell off its last line and returned 0.
- Fix: the wrapper now ends with `exit $LASTEXITCODE`, which the scheduled task reports as its result.
- Regression test: a deliberately wrong expected-mode list produces a nonzero task result; the default and live-update checks pass.

### B-050: A description change departed the monitor and never re-created it
- Status: fixed
- Area: driver
- Platform: Windows 11 guest
- Found: 2026-12-09, the first live update to a list containing a new mode after the monitor-recreation worker landed.
- Symptom: `swdevice --control-only --modes 1600x900@60,1280x720@50` reported success, but the LibreTab display disappeared; only the basic adapter remained.
- Root cause: `EvtRefreshWork` cleared `update_pending` at the top of each iteration. The re-create branch called `IddCxMonitorDeparture` and `continue`d; the next iteration saw no pending work and returned before `CreateMonitorObject`.
- Fix: after a successful departure the worker re-arms `update_pending` for one more pass, which creates and arrives the replacement monitor. `EvtDeviceReleaseHardware` also stops and flushes the worker before the adapter is torn down, this commit.
- Regression test: `LIBRETAB_CONTROL_MODES=1600x900@60,1280x720@50 LIBRETAB_CHECK_MODES=1600x900@60,1280x720@50 LIBRETAB_CHECK_TARGET=1600x900@60 just vm-driver win11 check`. In-place subset changes and later additions/removals were also verified against the running device.

### B-049: The control interface was not ready when device creation returned
- Status: fixed
- Area: driver / display backend
- Platform: Windows 11 guest
- Found: 2026-12-09, creating the software device with a custom mode list.
- Symptom: `swdevice --modes 1600x900@60,1280x720@59.94` printed `created Some("SWD\\LibreTab\\LibreTabIdd")` and then `could not set the mode list: display backend error: the LibreTab driver control interface is not present`.
- Evidence: an instrumented `CM_Get_Device_Interface_List_SizeW` returned length 1 with an empty list immediately after the PnP callback, then length 69 with the real path a moment later.
- Root cause: `SwDeviceCreate` completing means PnP created the device node; `EvtDeviceAdd` and `WdfDeviceCreateDeviceInterface` can still be running, so the interface is not published yet. The first cut treated the empty list as permanently absent.
- Fix: `IddCxControl::open_for_device` retries `try_open` every 100 ms for up to 5 s. An empty list, or a path that disappears between the list and `CreateFileW`, means "not there yet"; access denied still fails immediately.
- Regression test: creating a device with a non-default mode list succeeds, and every `just vm-driver win11 check` run exercises the create-then-update path.

### B-048: New target modes outside the monitor description are never exposed
- Status: fixed
- Area: driver
- Platform: Windows 11 guest
- Found: 2026-12-09, live mode-update experiments in the VM.
- Symptom: after a control update to `{1600x900@60, 1280x720@59.94}`, the OS showed no LibreTab display. With description `{2000x1200@60, 1920x1080@60, 1024x768@60}` and target `{2000x1200@60, 1600x900@60}`, only `2000x1200@60` appeared.
- Evidence: the OS-visible mode list is the intersection of `EvtIddCxMonitorGetDefaultDescriptionModes` and `EvtIddCxMonitorQueryTargetModes`. `IddCxMonitorUpdateModes` changes only the target list; the description is fixed for the life of an `IDDCX_MONITOR`.
- Root cause: the first cut applied every host update with `IddCxMonitorUpdateModes`, so a mode that was not in the original default description could never appear.
- Fix: the driver keeps the target list and a description union. A target change already covered by the description uses `IddCxMonitorUpdateModes`. Otherwise a WDF work item calls `IddCxMonitorDeparture`, creates a new monitor with the expanded description, and calls `IddCxMonitorArrival`. `IddCxMonitorDeparture` destroys the monitor object, so the driver must not call `WdfObjectDelete` on it (ADR-0032), this commit.
- Regression test: the live-update `just vm-driver win11 check` above; adding `1280x800@60` to a list and then removing it again also works.

### B-047: A running device host locks the next Rust build
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, the second `just vm-driver win11 check` after replacing devgen with the Rust host.
- Symptom: `link.exe` failed with `LNK1104: cannot open file 'C:\libretab-host\target\release\examples\swdevice.exe'`.
- Root cause: the first run's scheduled task still held the device open by running that executable. The install script stopped it, but the Rust build ran before the install script.
- Fix: `driver.sh` stops `LibreTabDeviceHost` and any previous `swdevice` process before invoking Cargo, in addition to the install-time cleanup.
- Regression test: `just vm-driver win11 check` twice in a row without a guest reboot. Both builds link and both display probes pass.

### B-046: The display probe missed adapters numbered above 8
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, first green run of the frame-consuming driver (`just vm-driver win11 check`).
- Symptom: the driver, monitor and mode list were all fine (`2000x1200@60` in `Win32_VideoController`), but the probe printed only `\\.\DISPLAY1` and failed with `no display reports a 2000x1200@60 mode`.
- Evidence: enumerating with `EnumDisplayDevices` showed the LibreTab adapter at `\\.\DISPLAY9` (and `DISPLAY10` after the next reinstall), attached, at `2000x1200@60`.
- Root cause: `check-display.ps1` looped over a hardcoded `1..8`. Windows does not renumber display adapters contiguously after a device is removed and re-added, so the bound was wrong.
- Fix: enumerate adapters with `EnumDisplayDevices(NULL, i, …)` and probe every name it returns, this commit.
- Regression test: `just vm-driver win11 check` twice in a row. The installed device is re-created each time, which has moved the adapter to `DISPLAY9` and `DISPLAY10`; both runs pass.

### B-045: IddCx kills the driver for not consuming frames
- Status: fixed
- Area: driver
- Platform: Windows 11 guest
- Found: 2026-12-07, `just vm-driver win11 check` after the monitor first arrived. The device showed `Error` (Code 43) and nothing but the basic adapter was attached to the desktop.
- Symptom: `Microsoft-Windows-DriverFrameworks-UserMode` 10120/10121 every ~10 s ("runtime failure … hosting process has been terminated"), then 10111/10112, and a WER `WUDFVerifierFailure` for `LibreTabIdd.dll` with `ErrorNumber=0x501000400000200` and `FxVerifierDriverReportedBugcheck`. Setting `TerminateIndirectOnStall=0` under `HKLM\SYSTEM\CurrentControlSet\Control\GraphicsDrivers` kept the device up, which isolated it to the IddCx stall watchdog.
- Root cause: `EvtIddCxMonitorAssignSwapChain` returned success without ever calling `IddCxSwapChainReleaseAndAcquireBuffer`/`IddCxSwapChainFinishedProcessingFrame`. The `IddCx.h` contract is explicit: if the driver does not call `FinishedProcessingFrame` within 10 seconds of `hNextSurfaceAvailable` being signalled, the OS bugchecks the driver (B-045 is the driver-side consequence of the documented watchdog, not a framework bug).
- Fix: `SwapChainProcessor` starts a worker thread that creates a D3D11 device on the render adapter, calls `IddCxSwapChainSetDevice`, then acquires, finishes and re-acquires frames until the chain is unassigned. `UnassignSwapChain` and the monitor's WDF cleanup callback join the worker so it never touches a dead chain. Pixels are dropped until the daemon link exists.
- Regression test: `just vm-driver win11 check` with the watchdog at its default (the registry override removed). The device stays `OK` and the probe reaches `2000x1200@60`; no `DriverFrameworks-UserMode` 1012x events appear during the run.

### B-044: Re-installing the driver needs a reboot it should not need
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, the second `just vm-driver win11 check` after changing `Driver.cpp`.
- Symptom: the install step stopped at `pnputil install failed (exit 3010)` with "System reboot is needed to complete install operations". The dev loop was left with `oem2`/`oem3`/`oem4` copies of the same package.
- Root cause: the previous device still bound the loaded `LibreTabIdd.dll`, so the driver store could not replace it in place; each install also staged another `oemN` package instead of replacing the old one.
- Fix: `install-driver.ps1 -ReplaceExisting` removes the test device and every staged LibreTab package before signing and staging; `driver.sh` passes the switch. A remaining 3010 is now reported as an actionable error instead of a generic failure. The harness now also stops the Rust device host before building and installing (B-047).
- Regression test: `just vm-driver win11 check` twice in a row, the second with a changed binary. Both must reach `2000x1200@60` without a guest reboot.
- Notes: the production uninstall and upgrade flow needs the same idea, but must not remove a device the daemon owns.

### B-043: A second D0 entry creates a duplicate IddCx adapter
- Status: fixed
- Area: driver
- Platform: Windows 11
- Found: 2026-12-07, self-review of the first driver cut before committing.
- Symptom: `EvtDeviceD0Entry` guards on `DeviceContext::adapter`, but the handle was never written, so the guard never fired. Idle power-down and resume would call `IddCxAdapterInitAsync` a second time for the same device.
- Root cause: `IDARG_OUT_ADAPTER_INIT::AdapterObject` was discarded after the async init call.
- Fix: store `out.AdapterObject` in the device context when `IddCxAdapterInitAsync` succeeds, this commit.
- Regression test: none yet; it needs a D0/reboot cycle in the VM (the driver currently never power-downs during the check).
- Notes: valid immediately even though `EvtIddCxAdapterInitFinished` runs later.

### B-042: Setup logs a WDF schema notice for the UMDF section
- Status: wontfix (a Windows setupapi notice, not a driver defect)
- Area: driver / packaging
- Platform: Windows 11 guest (build 26300)
- Found: 2026-12-07, first install of the production driver (`just vm-driver win11 install`).
- Symptom: `C:\Windows\INF\setupapi.dev.log` logs `! inf: Using WDF schema version 2.23 when section requires version 2.25. Section = [LibreTabIdd_Install.NT.Wdf]` while the package is configured. The driver still binds and the monitor appears.
- Investigation (2026-12-09): read the log around the message. Setup continues normally: `WUDFRd` is updated, `LibreTabIdd.dll` is hardlinked into `%SystemRoot%\System32\drivers\UMDF`, the `WUDF\Services\LibreTabIdd` keys are written and the section ends with `Exit status: SUCCESS`. After a fresh `just vm-driver win11 install`, `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\WUDF\Services\LibreTabIdd` has `WdfMajorVersion=2`, `WdfMinorVersion=25`, `ImagePath=...\UMDF\LibreTabIdd.dll` and `WdfExtensions=IddCx0102`, and `Get-PnpDevice` reports `OK` for `SWD\LibreTab\LibreTabIdd`.
- Root cause: the 2.23 in the message is the schema setupapi selects for the `.NT.Wdf` section, not the UMDF library the driver is bound to. The driver's own `UmdfLibraryVersion=2.25.0` is what lands in the registry and what the framework uses. No INF directive changes setupapi's selection; the INF follows the documented UMDF pattern (`Include=WUDFRD.inf` plus a `.Wdf` section).
- Fix: none. The line is a warning (`!`), not an error (`!!!`), so the INF keeps `UmdfLibraryVersion=2.25.0`. Documented as known install noise in `driver/windows/README.md`.
- Regression test: `just vm-driver win11 install` installs and binds the device (`OK`), and the `helper` stage proves frames still arrive through it. Reopen if a future Windows build turns the notice into a load failure.

### B-041: InfVerif looks for an x86 verifier the WDK does not ship
- Status: wontfix
- Area: build
- Platform: Windows 11 guest
- Found: 2026-12-07, the first production driver build (and earlier in spike S4).
- Symptom: the build logs `INF verification exception: Unable to load DLL 'x86\InfVerif.dll'`, but MSBuild exits 0 and produces the package.
- Evidence: WDK 26100.6584 only ships `build\10.0.26100.0\bin\{x64,arm64}\infverif.dll`; the MSBuild task still probes an x86 path in this kit layout.
- Root cause: upstream kit packaging/task mismatch, not LibreTab code.
- Fix: none; the catalog is regenerated and re-signed by `install-driver.ps1` anyway, so verification output is not trusted blindly.
- Regression test: none. `just vm-driver win11 build` must keep exiting 0.
- Notes: if a future WDK fixes the path, remove this entry's warning from the driver README.

### B-040: The driver headers must include `windows.h` before `iddcx.h`
- Status: fixed
- Area: driver
- Platform: Windows 11 guest
- Found: 2026-12-07, the first build of `driver/windows/`.
- Symptom: MSBuild failed compiling `Driver.cpp` with undefined Windows types from `iddcx.h` (`DWORD`, `LUID`, `DISPLAYCONFIG_*`).
- Root cause: `iddcx.h` reaches `winioctl.h`/DXGI headers, which expect the user-mode Windows types. WDF's own headers only pull in the WDM subset, so the include order matters.
- Fix: `Driver.h` includes `<windows.h>`, `<wudfwdm.h>`, `<wdf.h>`, `<iddcx.h>` in that order, with a comment on why, this commit.
- Regression test: `just vm-driver win11 build` (the compile is the regression test).
- Notes: `Modes.h` includes `<iddcx.h>` too; it relies on `Driver.h` having included `<windows.h>` first, so keep the order in `Driver.h` if either header is touched.

### B-039: The driver toolset needs the Spectre runtime libraries
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, the first S4 driver build after B-038: MSBuild selected `WindowsUserModeDriver10.0` and then stopped.
- Symptom: `error MSB8040: Spectre-mitigated libraries are required for this project`.
- Root cause: the IddCx sample's vcxproj sets `Driver_SpectreMitigation = Spectre`, and the Build Tools install only had the C++ workload, not the matching Spectre runtime libraries.
- Fix: `scripts/vm/win11/toolchain.ps1` adds `Microsoft.VisualStudio.Component.VC.Runtimes.x86.x64.Spectre`, and only writes `C:\toolchain-done.txt` once `VC\Tools\MSVC\<version>\lib\spectre\x64` exists.
- Regression test: `just vm-toolchain win11` then the S4 build completes; the toolchain output lists the toolset path.
- Notes: keeping Spectre mitigation on is the right default for a driver; disabling it in the project would have hidden the missing dependency.

### B-038: The WDK toolset is a Visual Studio component, not part of the kit
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, the first S4 build in the dev VM: the WDK installer had reported success, but MSBuild could not find the driver toolset.
- Symptom: `error MSB8020: The build tools for WindowsUserModeDriver10.0 (Platform Toolset = 'WindowsUserModeDriver10.0') cannot be found`.
- Root cause: the WDK bundle installs the MSBuild toolset VSIX only when the "Windows Driver Kit" Visual Studio component is already present, and that component (`Microsoft.VisualStudio.Component.WDK`) is not offered by the Build Tools product. The bundle therefore installed the kit (headers, libraries, Inf2Cat) and silently skipped the toolset. Build Tools has its own component, `Component.Microsoft.Windows.DriverKit.BuildTools`, which registers `WindowsUserModeDriver10.0`.
- Fix: `scripts/vm/win11/toolchain.ps1` adds that component to the initial Build Tools install and always checks for it afterwards, running the Visual Studio installer in `modify` mode when the toolset directory is still missing (existing or partial installs).
- Regression test: `just vm-toolchain win11` reports `toolset=C:\BuildTools\MSBuild\Microsoft\VC\v170\Platforms\x64\PlatformToolsets\WindowsUserModeDriver10.0`, and the S4 build uses that toolset.
- Notes: the WDK setup log shows `WDKVsixComponentRequired=1` and then skips the VSIX, which is the visible symptom of the same problem.

### B-037: The WDK headers live in a versioned `iddcx` subdirectory
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, the second `just vm-toolchain win11`: the WDK installer exited 0, but the script still reported `IddCx.h still missing`.
- Symptom: `TOOLCHAIN FAILED: IddCx.h still missing after the WDK install`; `Include\10.0.26100.0\um` contained an `iddcx` directory with `1.0` … `1.10`, not a top-level `IddCx.h`.
- Root cause: the WDK 26100 layout nests IddCx headers per interface version under `um\iddcx\<major>.<minor>\IddCx.h`, and the check assumed the older flat `um\IddCx.h`.
- Fix: check for the `um\iddcx` directory instead, and record that path in `C:\toolchain-done.txt`.
- Regression test: `just vm-toolchain win11` re-run completes and the S4 build resolves IddCx through the WDK toolset.
- Notes: the versioned layout is what lets the vcxproj pin `IDDCX_VERSION_MAJOR/MINOR`.

### B-036: The SDK bundle no longer accepts the `/features` switch
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, the first `just vm-toolchain win11`: Visual Studio Build Tools installed, then the SDK installer exited 1001.
- Symptom: `TOOLCHAIN FAILED: Windows SDK 26100 installer failed with exit 1001`; the SDK log said `ERROR: The following features specified by the /features switch are not available: OptionId.WindowsSoftwareDevelopmentKit`.
- Root cause: the fwlink now resolves to SDK bundle 10.1.26100.6901, which no longer offers that optional feature. The script was written against the older 26100.6584 bundle.
- Fix: install the SDK with `/quiet /norestart /log C:\sdk-install.log`; the default component set includes the headers and tools. The same change logs the WDK install.
- Regression test: `just vm-toolchain win11` re-run skips the SDK and finishes; the S4 driver build uses the installed headers.
- Notes: pinning the fwlink number would not help, because Microsoft updates the payload behind it.

### B-035: `serde_json` 1.0.154 had a RawValue validation vulnerability
- Status: fixed
- Area: build / dependencies
- Platform: all
- Found: 2026-12-07, `just ci` -> `cargo deny check` after the advisory database gained RUSTSEC-2026-0649.
- Symptom: `error[vulnerability]: Deserializing RawValue from Map skips JSON validation` for `serde_json 1.0.154`.
- Root cause: the advisory was published after the lockfile last moved. `serde_json`'s `RawValue` deserialized from a `Map` could hold commas or newlines, so a value could smuggle extra fields into an enclosing JSON document.
- Fix: `cargo update -p serde_json` (1.0.154 -> 1.0.157, the first patched release).
- Regression test: `cargo deny check` and `cargo audit` in `just ci` / CI.
- Notes: the advisory only affects code that builds a `RawValue` from a `serde_json::Map`; taking the update is cheaper than auditing every use.

### B-034: A stale advisory ignore failed `cargo deny check`
- Status: fixed
- Area: build
- Platform: all
- Found: 2026-12-07, `just ci` failed in `lint` with `advisory-not-detected` for RUSTSEC-2026-0620.
- Symptom: `error[advisory-not-detected]: advisory was not encountered` pointing at the `ignore` entry in `deny.toml`.
- Root cause: `deny.toml` ignored RUSTSEC-2026-0620 for `curve25519-dalek` 4.x, but the lockfile already had 5.1.0 through `snow` 0.10.2, so the advisory no longer matched anything. `cargo-deny` treats an unused ignore as an error.
- Fix: remove the ignore entry. The dependency is now on a version the advisory does not cover.
- Regression test: `cargo deny check` in `just ci`; it fails if an ignore ever goes stale again.
- Notes: the ignore's own "revisit when snow accepts curve25519-dalek >= 5.1.0" condition had been met; nothing noticed until the advisory check ran.

### B-033: Windows saw one CPU because the vCPUs were four sockets
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, the first passing `just vm-test win11 smoke` run reported `cpu_count FAIL: 1 logical processors` while `virsh vcpuinfo` showed four running vCPUs.
- Symptom: `Get-CimInstance Win32_ComputerSystem` reported `NumberOfLogicalProcessors = 1`, and the smoke suite failed its CPU check.
- Root cause: `virt-install --vcpus 4` on this libvirt produced `-smp 4,sockets=4,cores=1,threads=1`. Windows client editions are licensed for one physical socket, so the guest used one socket = one core.
- Fix: pass `--vcpus "$VM_VCPUS,sockets=1,cores=$VM_VCPUS,threads=1"` in `vm_common_args`.
- Regression test: the `cpu_count` check in `win11/smoke.ps1` now passes with 4; verified with a dedicated domain before changing the harness.
- Notes: booting without the Hyper-V enlightenments still showed 1 CPU, which ruled them out and pointed at the topology.

### B-032: The harness could not read the libvirt-owned UEFI NVRAM
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, freezing the first working base image: `cp: cannot open .../win11-install.nvram: Permission denied`.
- Symptom: `just vm-freeze` (and the same step in `setup.sh`) failed after shutting the guest down; the NVRAM file was `-rw------- libvirt-qemu`.
- Root cause: libvirt's security manager chowns domain NVRAM files to the unprivileged qemu user, so the harness cannot copy one into `base/`.
- Fix: stop copying NVRAM at all. Provisioning copies `\EFI\Microsoft\Boot\bootmgfw.efi` to the UEFI fallback path `\EFI\BOOT\BOOTX64.EFI` on the ESP, so a fresh NVRAM from the firmware template boots Windows. Test and dev domains now start with `--boot uefi,loader_secure=no` and no `nvram=` file.
- Regression test: a domain booted with no NVRAM reached SSH in 30 s, then `just vm-test win11 smoke` passed twice.
- Notes: this also removes a whole class of "stale NVRAM" failures and makes the base image a single file.

### B-031: `New-Item -Force` on an existing registry key aborted provisioning
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, `just vm-setup win11`: the guest reached the desktop, sshd was installed, then provisioning stopped with `Cannot delete a subkey tree because the subkey does not exist`.
- Symptom: `C:\vm-provision-failed.txt` and the transcript pointed at the first tuning command; `C:\vm-provisioned.txt` was never written.
- Root cause: Windows PowerShell 5.1's registry provider implements `New-Item -Force` on an existing key by deleting and recreating it, and `HKLM:\SYSTEM\CurrentControlSet\Control\BitLocker` already exists, so the delete-and-recreate failed.
- Fix: add an `Ensure-Key` helper that calls `New-Item` only when `Test-Path` is false, and use it for every key the tuning writes.
- Regression test: the corrected provisioning script ran to "done" in the kept VM and the marker appeared; the subsequent smoke runs pass.
- Notes: `New-ItemProperty -Force` is fine; only `New-Item -Force` has this behaviour.

### B-030: The OpenSSH firewall rule only covered the Private profile
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, `just vm-setup win11` waited an hour for SSH even though `sshd` was running and listening on `0.0.0.0:22`.
- Symptom: from the host, the guest answered ARP but TCP 22 timed out; in the guest, `Get-NetConnectionProfile` showed `NetworkCategory: Public` while the `OpenSSH-Server-In-TCP` rule had `Profile: Private`.
- Root cause: libvirt's NIC has no domain/network identity, so Windows classifies it as Public, and the inbox OpenSSH rule only allows the Private profile. The old provisioning code skipped creating a rule because one with that name already existed.
- Fix: set the harness network profile to Private and widen the existing rule with `Set-NetFirewallRule ... -Profile Any` (or create it with `-Profile Any`).
- Regression test: `just vm-test win11 smoke` connects and passes twice; the run's SSH wait succeeds in seconds.
- Notes: the old code's `if (-not (Get-NetFirewallRule ...))` check made this invisible: a rule existed, just not for the active profile.

### B-029: `awk ... exit` killed the harness with SIGPIPE under pipefail
- Status: fixed
- Area: testing (VM harness)
- Platform: Linux host
- Found: 2026-12-07, the boot diagnostic exited immediately with status 141 after the answer ISO was built.
- Symptom: the script stopped at `DISK_TARGET=$(virsh domblklist ... | awk '... { print $3; exit }')` and nothing after it ran.
- Root cause: `awk`'s `exit` closes the read end while `virsh` is still writing. `virsh` dies of SIGPIPE, and `set -o pipefail` turns that into a fatal 141.
- Fix: read the whole stream with a `!found` flag instead of `exit` in the disk-target and `disk_allocation` pipelines, and add a shared `guest_ip` helper used by `wait_for_ip`, `wait_for_ssh` and `setup.sh`.
- Regression test: none automated; the boot diagnostic and the full setup run exercise these paths.
- Notes: `wait_for_ip` and `wait_for_ssh` already used the `exit` pattern and only worked because the small output sometimes fit in the pipe buffer before `awk` closed it; the fix makes that deterministic. The first version of `disk_allocation` also passed `--bytes`, which this libvirt does not have; `domblkinfo` reports bytes by default.

### B-028: The short boot-prompt poke missed the CD prompt on a cold VM
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, `just vm-setup win11` after the B-027 fix: no DHCP lease after 60 minutes.
- Symptom: the cleanup screenshot showed "Press any key to boot from CD or DVD......" followed by `BdsDxe: No bootable option or device was found`, so the installer never booted.
- Root cause: OVMF POST on a cold VM took longer than B-025's 16 s Enter window, so no key arrived while the CD prompt was up; the prompt timed out and firmware fell through to the empty disk.
- Fix: answer the prompt with an arrow key for a full minute. An arrow satisfies "any key" but cannot press Cancel on Setup's progress screen, so the longer window is safe and supersedes B-025's short Enter window. The DHCP wait also fails fast at 15 minutes when the system disk has not grown past 100 MB.
- Regression test: none automated; a short diagnostic (screenshots plus `virsh domblkinfo`) and then the full `just vm-setup win11` are the check.
- Notes: `virsh domblkinfo <domain> <target> --bytes` reports the qcow2 allocation, which distinguishes a real install from a guest still sitting at the boot prompt.

### B-027: The provisioning retry loop aborted the OpenSSH feature install
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-07, `just vm-setup win11` with `LIBRETAB_VM_KEEP=1`: the guest reached the desktop and `provision.ps1` ran for 46 minutes, but sshd never appeared.
- Symptom: the transcript showed only the first step, "waiting for the OpenSSH Server capability", with no "attempt N failed" lines, and `C:\Windows\System32\OpenSSH\sshd.exe` was absent after 40 iterations.
- Evidence: `wait-18min.png` showed the script still in the capability loop; the CBS log showed `FCAcquirerWUClient: WULib DownloadProgress: [100 / 100]`; a single elevated `Add-WindowsCapability -Online -Name OpenSSH.Server~~~~0.0.1.0` in a fresh process installed it in ~15 minutes (`Online: True`, `RestartNeeded: False`, `sshd.exe` present).
- Root cause: DISM permits one online session at a time. The loop called `Get-WindowsCapability` and `Add-WindowsCapability` repeatedly in the same process; after the first attempt the session was left stale, so each subsequent `Add-WindowsCapability` returned a non-terminating error in about a minute and the `catch` never ran (hence no log lines). DNS, HTTPS and Windows Update access worked throughout.
- Fix: check for `sshd.exe` and run a single `Add-WindowsCapability` in an isolated child PowerShell process with its output redirected to a log, then fail with that log if the binary is still missing.
- Regression test: none automated; the VM harness is not run in CI. The end-to-end check is a clean `just vm-setup win11` followed by two `just vm-test win11 smoke` runs.
- Notes: the base image is built once and frozen, so the 15-minute Windows Update download is a one-time cost per base rebuild. If Windows Update is ever unavailable, the next step is an offline OpenSSH-Win64 package on the answer media.

### B-026: Invalid partition element names made Setup show the disk screen
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-06, after B-023/B-025: the install reached "Select location to install Windows 11" with Disk 0 unallocated, meaning `DiskConfiguration` was not applied.
- Symptom: the answer file's language and product-key settings applied, but Setup fell back to the manual disk screen. The earlier 60 s run only got past it because stray Enters clicked Next, then reached 21% before another Enter hit Cancel (B-025).
- Root cause: `CreatePartitions` and `ModifyPartitions` used a `<Partition>` child. The schema element names are `<CreatePartition>` and `<ModifyPartition>`, so the disk section was invalid and Setup ignored it (with `WillShowUI=OnError`, it showed the UI).
- Fix: use the correct element names, and add the MSR `ModifyPartition` entry (no format) so the modification order is 1, 2, 3, matching Microsoft's UEFI/GPT example.
- Regression test: none automated; the VM harness is not run in CI. The short diagnostic run (screenshots every 20 s) and then a full `just vm-setup win11` are the check.
- Notes: the rendered XML parses and contains three `CreatePartition` and three `ModifyPartition` elements. This was the actual cause of the earlier 60-minute stalls; B-023/B-025 were real but secondary.

### B-025: Late boot-prompt Enters cancelled the install
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-06, third `just vm-setup win11` attempt: no DHCP lease after 60 min; `install-failure.png` showed "Installing Windows 11, 21% complete" with an "Are you sure you want to quit?" dialog.
- Symptom: the install started (the answer file now works) but stopped at 21% behind a modal Cancel confirmation.
- Root cause: `setup.sh` sent `KEY_ENTER` every 2 s for 60 s to answer the media's "Press any key to boot from CD or DVD" prompt. Once Windows PE had loaded, a later Enter pressed the progress screen's Cancel button.
- Fix: send Enter for only ~16 s (8 presses), which covers the boot prompt and stops long before the setup UI appears.
- Regression test: none automated; the next `just vm-setup win11` run is the check.
- Notes: the boot prompt waits only a few seconds after QEMU's short UEFI POST, so a brief poke is sufficient. A future improvement would stop poking as soon as the base disk starts growing, but the fixed window is simpler and adequate. **Superseded by B-028**: on a cold VM the 16 s window can miss the prompt entirely; an arrow key for a full minute is both long enough and safe, because an arrow cannot press Cancel.

### B-024: A second setup run failed chmod on the libvirt-owned ISO
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest on Linux host
- Found: 2026-12-06, re-running `just vm-setup win11` after B-023.
- Symptom: `chmod: changing permissions of '...Windows11...iso': Operation not permitted`, then the recipe exited with status 1 before starting the install.
- Root cause: libvirt's dynamic ownership (`libvirt-qemu:libvirt-qemu`) is applied to domain disks, including the staged ISO, after the first launch. `scripts/vm/setup.sh` then ran an unconditional `chmod 644` as the unprivileged user.
- Fix: only run `chmod` when the current user still owns the ISO. Re-staging already writes a fresh `.part` file and renames it over the old one, which works because the directory is user-owned.
- Regression test: none automated; repeated `just vm-setup win11` / `just vm-test` runs are the check.
- Notes: the ISO stays `0644`, and the qemu user reads it as its owner. The base disk and NVRAM get the same treatment later.

### B-023: The unattended install stopped on the product-key page
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-06, first full `just vm-setup win11` attempt: the guest never got a DHCP lease; `install-failure.png` showed Windows Setup waiting on "Product key".
- Symptom: Windows Setup accepted the language settings from the answer file (the language page was skipped) but then showed the interactive product-key screen and never installed.
- Root cause: `Microsoft-Windows-Setup`/`UserData` had no `ProductKey` element. Without `WillShowUI=Never`, Setup prompts for a key even when the rest of the answer file applies.
- Fix: add `<ProductKey><WillShowUI>Never</WillShowUI></ProductKey>` to the `windowsPE` `UserData` block. The VM stays unactivated.
- Regression test: none automated; the VM harness is not run in CI. The next `just vm-setup win11` run is the check.
- Notes: the rendered XML parses, and `xorriso` confirms `autounattend.xml` is at the ISO root. The install media is en-US only; `WillShowUI=Never` lets Setup install image index 1 without a key.

### B-022: The smoke suite's test-signing check could never fail
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest
- Found: 2026-12-06, reviewing `scripts/vm/suites/win11/smoke.ps1` before its first run.
- Symptom: `Check 'test_signing' (($bcd -match 'testsigning\s+Yes').Count -gt 0) ...` would report PASS even if test signing were off.
- Root cause: PowerShell's unified `.Count` property returns 1 for any scalar, including `$false`, so `.Count -gt 0` is always true. `-match` on the single `Out-String` value already returns a boolean.
- Fix: use `[bool]($bcd -match 'testsigning\s+Yes')` directly.
- Regression test: none automated; the VM harness is not run in CI. The check's behaviour is verified by the smoke run on a guest with test signing on, and could be confirmed by flipping the BCD setting in a scratch overlay.
- Notes: same trap would affect any other scalar `-match ... .Count` check; none remain in the suite.

### B-020: virt-install 5.1 rejected the Hyper-V feature flags
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest on Linux host
- Found: 2026-12-06, running `just vm-setup win11` with virt-install 5.1.0.
- Symptom: `virt-install` exited immediately with `ERROR Unknown --features options: ['hyperv.relaxed', 'hyperv.vapic', 'hyperv.synic', 'hyperv.stimer', 'hyperv.tlbflush']`; the install never started.
- Root cause: virt-install 5.x requires the explicit `.state` suffix on boolean features (`hyperv.relaxed.state=on`), and `scripts/vm/lib.sh` used the older bare names.
- Fix: append `.state` to each Hyper-V feature in `vm_common_args`.
- Regression test: none automated. The VM harness needs libvirt/qemu and is not run in CI (`just ci` has no libvirt); `just vm-setup win11` is the check, and it now reaches the install. A `virt-install --dry-run` with the same args passes.
- Notes: `--clock hypervclock_present=yes` is still accepted and unchanged.

### B-021: QEMU could not read the Windows ISO under the home directory
- Status: fixed
- Area: testing (VM harness)
- Platform: Windows 11 guest on Linux host
- Found: 2026-12-06, immediately after B-020, with the ISO in `$HOME/Projects/libretab/vm-images/`.
- Symptom: `virt-install` failed with `Could not open '...Windows11...iso': Permission denied` while connecting to the QEMU monitor.
- Root cause: `qemu:///system` runs QEMU as the unprivileged `qemu` user, which cannot traverse a 0700 home directory. The harness warned about this for `$LIBRETAB_VM_DIR` but referenced the maintainer's ISO in place.
- Fix: `setup.sh` stages the ISO into `$ISO_DIR` (under `$LIBRETAB_VM_DIR`, world-traversable), cached by size, and uses the staged copy for `virt-install` and the recorded metadata.
- Regression test: none automated, for the same reason as B-020; `just vm-setup win11` now proceeds past QEMU startup.
- Notes: the staged copy is 8.5 GB; `$LIBRETAB_VM_DIR` is on the same filesystem and has room.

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
- Fix: `5fb1bf1`, 2026-12-06. Accept `AB24`/`XB24` as `PixelFormat::Rgba8`, convert either byte order with one const-generic kernel, dispatch on the frame's format in the encoder, and make the capture example honour it. evdi's plane formats are left alone: restricting them in the kernel patch would fix a userspace assumption.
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
- Fix: `a1b73b2`, 2026-12-06. Read the configuration back and require `enabled` plus `replication source:<source index>` before sampling; refuse a locked session; build first and run the capture binary directly; start one animation for the whole run; alternate evdi-on and evdi-off windows and report the pairwise difference; print the pixel format and a 2 s frame heartbeat so a dead output cannot look cheap.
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
