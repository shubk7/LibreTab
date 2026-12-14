# Testing

## Principles

- Most testing needs no real tablet and no VM.
- **VMs check that things work, not how fast they work.** Performance, latency and hardware encoding are measured only on real hardware.
- Tests are deterministic and return machine-readable results so people and agents can act on them.

## Fuzzing

`fuzz/` holds [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) targets for the code that parses peer-controlled bytes: `framing` (chunk parsing and reassembly) and `messages` (postcard decoding and validation). Fuzzing needs nightly and `cargo-fuzz`; `just fuzz-smoke` runs each target briefly and is part of `just ci`, while the CI workflow gives each target 30 seconds. Reproduce a crash with the artifact path that libFuzzer prints:

```
just fuzz framing fuzz/artifacts/framing/crash-<hash>
```

Keep the corpus out of git (`fuzz/corpus/` is ignored); commit only the targets and `fuzz/Cargo.lock`.

## Tiers

| Tier | What | Where | Command |
|---|---|---|---|
| 0 | Unit tests, property tests, protocol fuzz targets, encoder tests, Android binding tests and JVM unit tests | Host, no hardware | `just test`, `just test-encode`, `just fuzz-smoke`, `just android-test` |
| 1 | Integration against the **simulated tablet** (`libretab-simclient`) | Host, headless | `just sim` |
| 2 | VM suites: driver loads, monitor appears, modes enumerate, install/uninstall, compositor sees output | libvirt/QEMU VMs | `just vm-test <vm> <suite>` |
| 3 | Real hardware: latency, hardware encoders, pen/touch feel, thermal/power | Dev laptop + Tab S6 Lite | manual + `just bench` |

### Tier 1: simulated tablet
`libretab-simclient` speaks the protocol like the Android app. It performs pairing and reconnect, advertises a configurable mode list, decodes (software) and validates frames, and checks timestamps. Synthetic touch/pen injection is M4 work and needs the input messages that the protocol does not have yet. It makes the full host pipeline testable in CI without Android.

What to cover: pairing success/mismatch/timeout, reconnect and fallback, key revocation, mode list to EDID, back-pressure and frame dropping, channel priority (input is not starved by a keyframe), malformed frames, version mismatch.

Current Tier 1 coverage (`crates/libretab-simclient/tests/tier1.rs`): pairing with matching codes, both Noise roles, reconnect with stored keys, control round-trip, a multi-chunk video frame, pair-over-ADB against a mock ADB server, and sender-queue priority (control and input overtake a video frame). Negative cases: a rejected pairing (user drops `PendingPairing`) closes the peer's session, a zero-length record is rejected both during the handshake and after it (injected by wrapping the peer's stream, since `Session` owns its transport), a silent peer surfaces the transport's read timeout instead of blocking forever, and reconnecting with a changed host key fails with `PeerKeyMismatch`. Version mismatch is covered in `libretab-proto` (`noise::tests::rejects_incompatible_protocol_version`) because the `Hello` is checked inside the handshake. Still to add: back-pressure/drop behavior over a real slow stream.

`crates/libretab-daemon/examples/evdi_encode_loop.rs` is the manual Tier 2 reproducer for encoder recreation (B-008): run it with `LD_LIBRARY_PATH` pointing at libevdi, then switch `DVI-I-1` between modes with `kscreen-doctor` while it captures and encodes.

`crates/libretab-daemon/tests/daemon_flow.rs` runs the whole daemon against a mock ADB server and a simulated tablet: `status`/`devices`, numeric-comparison pairing (the host and tablet codes must match), the FFmpeg pipeline actually sending H.264 packets, `Ping`/`Pong` and `KeyframeRequest` control handling, `Disconnect`, IK reconnect with the stored key, `Unpair`, and `Shutdown`. The trust store's own unit tests cover permission rejection and persistence; the daemon test covers revocation through IPC.

The same file has a Wi-Fi variant: the simulated tablet listens on a loopback TCP port instead of the mock ADB server, and the daemon pairs, streams, disconnects and reconnects through `DeviceTarget::Wifi` by dialing the address the app would show. It runs with discovery disabled, so it tests the transport and the "one stored peer" key fallback without depending on multicast. `crates/libretab-core/src/wifi.rs` has unit tests for address preference and TXT parsing, plus `discovers_an_advertised_tablet`, which registers a real DNS-SD record and browses for it; that one is `#[ignore]`d because sandboxes and networks with client isolation block mDNS. Run it on the dev machine with `cargo test -p libretab-core --lib wifi -- --ignored`.

Timeouts are the caller's responsibility: `pair`/`reconnect` block on the transport. The daemon sets a read/write timeout for the handshake (`HANDSHAKE_TIMEOUT`, 20 s) and clears it before the session starts; the Tier 1 tests set `TcpStream::set_read_timeout` directly.

### Encoder tests

`libretab-encode` has two groups. Always (`just test`): configuration validation, frame geometry/stride checks, and the BGRA/RGBA to limited-range BT.709 4:2:0 converter (black/white levels, neutral chroma, primary-colour quadrants, padded source and destination strides). With `--features ffmpeg` (`just test-encode`, and CI): libx264 encode tests check that the first packet is an IDR carrying SPS and PPS in-band, a forced keyframe appears at the requested timestamp, `flush` is idempotent, and a frame with the wrong geometry is rejected. The NVENC test is ignored by default; run it on hardware with `cargo test -p libretab-encode --features ffmpeg nvenc -- --ignored`. Nothing decodes the output yet, so a bitstream that H.264 accepts but Android rejects would not be caught here.

### Display tests

`libretab-display` unit tests (`just test`) verify EDID 1.4 generation (base block layout, Standard Timings, DisplayID 1.3 extension overflow, checksums, invalid/oversized mode rejection) and `FakeDisplay` lifecycle (frame capture, dirty/unchanged/timeout behavior, mode switching, destroy). When `edid-decode` is installed, `cargo test -p libretab-display edid_decode -- --ignored` verifies `edid-decode --check` passes with zero warnings.

`just kwin-patch` builds KWin with the display-only platform GPU fix (ADR-0030). With evdi loaded, check that the evdi card is paired with the internal GPU rather than the software device (spike S7's test harness prints the selection); the distro build composites with llvmpipe and shows the cost in `kwin_wayland` CPU. Compare `kwin_wayland` CPU with both builds during a session (`top -b -p "$(pgrep -x kwin_wayland)"`).

### Tier 2: VM harness

Goal: check function in clean, repeatable environments. VMs never measure performance.

Guests:
- **Windows 11:** driver install with test signing, monitor creation, mode list as seen through Windows APIs, uninstall. Needed before spike S4.
- **KDE Plasma (Wayland) Linux guest:** evdi output appears, modes enumerate. **(verify evdi works in a guest; it may depend on the virtual GPU, see R-008.)** Needed before the first Linux Tier 2 suite.
- **Android emulator:** app-level checks over the ADB transport. USB/AOA are not testable. Needed when app tests start.
- A GNOME guest later, for compatibility checks.

Not testable in VMs: hardware encode/decode, real latency, USB/AOA, real pen behavior.

#### Design (ADR-0018)

libvirt (`qemu:///system`) + QEMU/KVM. Each VM has a **clean base image** (qcow2, never modified after provisioning). Every run:

1. Create a throwaway overlay on the base image (`qemu-img create -f qcow2 -b <base> -F qcow2 <overlay>`), plus fresh UEFI NVRAM and TPM state where needed.
2. Define and start a **transient** domain (`virsh create`) from an XML template in `scripts/vm/`.
3. Wait for SSH, copy build artifacts in, run the suite, collect logs.
4. Destroy the domain and delete the overlay, always (also on failure or timeout).

This avoids libvirt snapshot problems with UEFI/TPM state **(verify)** and guarantees a clean start.

#### Contract

Scripts under `scripts/vm/`, wrapped by `just vm-*`:

1. Every run starts from a clean base image and leaves nothing behind.
2. Idempotent, with timeouts. Never leaves a VM running.
3. Output is **one JSON object on stdout**; detailed logs go to a directory whose path is in the JSON.

```json
{
  "vm": "win11",
  "suite": "smoke",
  "image": "win11-base-1",
  "status": "pass | fail | error",
  "passed": 14,
  "failed": 1,
  "failures": [
    { "check": "monitor_enumerates", "message": "expected 1 virtual monitor, found 0" }
  ],
  "duration_s": 212,
  "logs": "target/vm-logs/win11-smoke-<timestamp>/"
}
```

For `status: "error"` the object also has an `error` string describing the harness failure (no DHCP lease, no SSH, suite produced no output).

`error` means the harness itself failed (VM would not boot, timeout, setup missing), as distinct from `fail` (a product check failed). Don't treat `error` as a product bug, but do log real harness defects in BUGS.md (area `vm-harness`).

Recipes (see the runbook below; `win11` is the only guest implemented so far):

```
just vm-setup <vm>                 # install the base image once (slow)
just vm-list
just vm-test <vm> <suite>
just vm-reset <vm>                 # stop throwaway runs; add --dev to drop the dev disk
just vm-shell <vm> <command>       # run one command in a throwaway guest
just vm-dev <vm> [command]        # persistent dev guest: installs and builds stay
just vm-toolchain <vm>            # install VS Build Tools + SDK + WDK in the dev guest
just vm-driver <vm> [stage]       # build/install/check/acl/frames/helper/ipc/gui/dist/installer the Windows display driver, daemon, dashboard, bundle and its install scripts (default: build)
```

`vm-test` and `vm-shell` always boot a throwaway overlay and delete it afterwards. `vm-dev` instead keeps one overlay per VM in `$LIBRETAB_VM_DIR/dev/`, so a driver toolchain, a built `.sys` file or a debugger setting survives between calls; the base image is still never modified. Use it for interactive driver work, and `vm-test` for anything that must be reproducible.

`vm-driver` is the driver development loop. `build` copies `driver/windows/` and the Rust workspace into the guest and compiles both the driver, the `swdevice` example and `libretab-display-host`; `install` additionally test-signs and stages the package and starts the production `IddCxDevice` wrapper in an elevated scheduled task (`SWD\LibreTab\LibreTabIdd`); `check` runs a console-session probe that fails unless the virtual display offers and accepts `2000x1200@60`; `acl` proves that the same control client is rejected under a limited token (the `LibreTabIdd.inf` security descriptor allows SYSTEM and Administrators only); `frames` animates the console desktop with `scripts/windows/animate-desktop.ps1` and captures the driver's frame ring through `examples/swdevice.rs --capture`, failing unless at least 20 frames arrive at the expected size with changing content, then repeating the capture after a live switch to 1920x1080@60 (a surface-size change must appear as a new ring generation); and `helper` starts `libretab-display-host` elevated, runs `examples/display_client.rs` from a **limited** scheduled task, and fails unless the client receives changing frames at 2000x1200 through duplicated handles, then keeps one client alive across a live switch to 1920x1080 (the client must re-attach to the new generation), and finally runs `libretab doctor`, which must report the helper and its 2000x1200 ring as healthy. `ipc` builds `libretabd`/`libretab` without FFmpeg, starts the daemon from a limited console-session task and checks the Windows named pipe from the SSH session: `status` must work across sessions, a second daemon must be rejected as already running, and `shutdown` must exit the task cleanly. `gui` builds the Slint dashboard, starts it in the console session against a fake daemon and fails unless the process stays alive with a `LibreTab` window, then starts it again with `--tray` and fails unless the tray icon is created (the hidden window must stay alive without "system tray unavailable"). `dist` runs `scripts/windows/dist.ps1` with `-SkipDriverBuild -NoFfmpeg` (the VM has no FFmpeg headers), signs the already-built driver, writes the `.zip` to `C:\libretab-dist`, and its built-in check verifies the archive contents and the syntax of `install.ps1`/`uninstall.ps1`; `installer` builds the same bundle, extracts it, runs its `install.ps1` from an elevated task and requires the binaries in `C:\Program Files\LibreTab`, the helper's logon task, the present `SWD\LibreTab\LibreTabIdd` device and an `ok` display-helper line from the installed `libretab doctor`, then runs the bundle's `uninstall.ps1` and requires the install directory, helper task, device and test certificate to be gone. The scheduled tasks are necessary because `SwDeviceCreate` needs administrator access, display work must run in the interactive console session, and an SSH-started child dies with its session. The driver package is left in `C:\libretab-driver\x64\Release\LibreTabIdd` and the Rust host in `C:\libretab-host` inside the dev overlay. `check`, `acl`, `frames`, `helper`, `ipc` and `gui` run from interactive scheduled tasks; the ACL check uses `-RunLevel Limited` and expects exit 1 with `Access is denied (0x80070005)`. The frame section is administrator-only, so the direct capture client must run elevated; `LIBRETAB_CAPTURE_SECONDS` overrides the 5-second capture window and `LIBRETAB_HELPER_MODES` the mode list used by the `helper` stage.

The check takes three environment overrides: `LIBRETAB_CONTROL_MODES` applies a live mode list through the control IOCTL before enumerating, `LIBRETAB_CHECK_MODES` is the exact list the OS must expose, and `LIBRETAB_CHECK_TARGET` is the mode the probe must switch to. Use integer refresh rates in expectations: Windows reports a 59.94 Hz target mode as both `@59` and `@60`, the same as a real monitor (ADR-0032). Example:

```
LIBRETAB_CONTROL_MODES=1600x900@60,1280x720@50 \
LIBRETAB_CHECK_MODES=1600x900@60,1280x720@50 \
LIBRETAB_CHECK_TARGET=1600x900@60 \
just vm-driver win11 check
```

`vm-toolchain` installs the VS Build Tools driver component (`Component.Microsoft.Windows.DriverKit.BuildTools`) and the Spectre runtime libraries in addition to the SDK and WDK: the WDK's own installer does not register the `WindowsUserModeDriver10.0` MSBuild toolset for Build Tools (B-038), and the driver projects build with Spectre mitigation (B-039). It also installs the repo-pinned Rust MSVC toolchain for the software-device host. Display checks must run in an interactive session; SSH lands in session 0, which has no displays.

#### VM setup runbook (for the agent)

Rules:
- **Set up lazily**, when a VM is first needed (Windows 11 before S4, KDE guest before the first Linux Tier 2 suite, emulator when app tests start). Don't build everything up front.
- **Ask the maintainer before every `sudo` command**, saying what it does and why.
- The maintainer supplies the Windows 11 ISO (path in the gitignored `scripts/vm/local.env`; ask if unset). Never download Windows images.
- Images and state live under `$LIBRETAB_VM_DIR` (default `/var/lib/libvirt/images/libretab`), **outside the repo**. Commit only scripts, XML/answer-file templates and docs, so everything can be rebuilt. The default is under libvirt's image directory because `qemu:///system` runs QEMU as the unprivileged `qemu` user, which cannot traverse a 0700 home directory.
- Never touch real disks, partitions or the host bootloader.
- Package names below are for Arch/CachyOS and need verifying. Resource plan on the 16 GB dev machine: Windows 4 vCPU / 6 GB RAM / 64 GB sparse disk (about 25 GB used), Linux guest 4 vCPU / 4-6 GB RAM / 30 GB disk, one VM at a time, close Android Studio and the emulator first.

Steps:

1. **Host packages (sudo).** `qemu-desktop`, `libvirt`, `virt-install`, `edk2-ovmf`, `swtpm`, `dnsmasq`, `libisoburn` (provides `xorriso`, used to build the answer ISO) and `osinfo-db` (so `--os-variant win11` is known). `virtio-win` is **not** needed: the harness uses SATA and an e1000e NIC, both of which Windows has inbox drivers for. The VMs check correctness, not throughput. Then check `virt-host-validate qemu` shows KVM usable.
2. **Enable libvirt (sudo).** Enable `libvirtd.socket` and `virtlogd.socket`, start and autostart the `default` network, and add yourself to the `libvirt` group. Log out and back in; then `virsh -c qemu:///system list --all` must work without sudo. Also create the state directory with `sudo install -d -m 0755 -o "$USER" -g "$(id -gn)" /var/lib/libvirt/images/libretab` (0755 so the `qemu` user can traverse it).
3. **Configure the harness.** Copy `scripts/vm/local.env.example` to `scripts/vm/local.env` (gitignored) and set `LIBRETAB_WIN11_ISO` to the maintainer-provided Windows 11 ISO. The scripts create the rest of the layout and a dedicated ed25519 key on first use.
4. **Linux KDE guest.** Start from the official Arch Linux cloud image (qcow2) and a cloud-init seed ISO (user, SSH key). Provision: Plasma with SDDM autologin into a Wayland session, `sshd`, kernel headers, DKMS, `evdi-dkms` and `v4l2loopback-dkms` (the AUR build may need a helper inside the guest), runtime libraries for the host binaries. Smoke-check that the Plasma Wayland session is running and `/dev/dri` exists, then power off and mark the image read-only. Name: `kde`. **Not implemented yet**; `just vm-setup` currently accepts `win11` only.
5. **Windows 11 guest.** `just vm-setup win11` (20-40 minutes) does it end to end: UEFI (OVMF) **without Secure Boot** and a software TPM 2.0 via `swtpm`; an unattended install from an answer ISO generated from `scripts/vm/win11/autounattend.xml.tmpl` with a random local-account password kept only in `$LIBRETAB_VM_DIR/ssh/`; SATA/e1000e hardware; `bcdedit /set testsigning on`; VBS/HVCI and Windows Update automatic installs disabled. `scripts/vm/win11/provision.ps1` installs the OpenSSH server, authorizes the harness key (password auth is disabled), installs the UEFI fallback boot loader, writes `C:\vm-provisioned.txt` and the setup script waits for it before shutting the guest down and freezing the disk read-only. Test and dev runs get a fresh NVRAM from the firmware template: the fallback loader (`\EFI\BOOT\BOOTX64.EFI` on the ESP) is what lets Windows boot without a saved NVRAM boot entry, because libvirt owns that file and the harness cannot copy it (B-032). The OpenSSH server is a Windows Update on-demand feature and its install can spend 15+ minutes downloading, so provisioning runs it once in an isolated process and the SSH wait allows a full hour. Provisioning also sets the network profile to Private and widens the OpenSSH firewall rule to every profile, because a libvirt NIC is classified as Public (B-030). Unactivated Windows is fine for testing; licensing is the maintainer's responsibility. The script also pokes an arrow key at the UEFI boot prompt, because there is no human at the console and an arrow satisfies the prompt without being able to press Setup's Cancel button.
6. **Android emulator.** With the Android SDK `cmdline-tools`: `sdkmanager` for `emulator`, `platform-tools` and an x86_64 system image, `avdmanager` to create a tablet-like AVD, run headless with KVM. Wrap in `scripts/android/` and add `just` recipes when needed. **Not implemented yet.**
7. **Suites.** Live in `scripts/vm/suites/<vm>/<suite>.ps1` (Windows) or `.sh` (Linux). A suite prints `CHECK<TAB>name<TAB>PASS|FAIL<TAB>message`; `test.sh` turns those into the JSON result. `win11/smoke.ps1` checks the guest is ready to build and load a test-signed IddCx driver (Windows 11, 64-bit, test signing, Secure Boot off, VBS off, TPM ready, sshd, administrator with a high-integrity token, IddCx/WUDF present, `pnputil`, disk space). Driver-install and monitor-enumeration checks belong in a suite added with the S4 driver.
8. **Validate.** Run `just vm-test win11 smoke` twice. Both runs must behave identically, and afterwards `virsh list --all` and `$LIBRETAB_VM_DIR/overlays` must be empty. Use `LIBRETAB_VM_KEEP=1 just vm-test ...` to leave a failing domain running for inspection. Fix harness bugs, log them in BUGS.md, and update `docs/DEVELOPMENT.md` and the `justfile` table.

### Tier 3: measurement on real hardware
- **Glass-to-glass latency:** mirror the laptop panel onto the evdi output (`kscreen-doctor output.DVI-I-1.mirror.eDP-1`), open `spikes/s3-android-decode/latency-clock.html` fullscreen on the host, and photograph the host screen and the tablet in one frame. Read the host time and the tablet time and take the difference; a bright page keeps the camera exposure short so the millisecond digits stay sharp. Put both outputs at the same refresh rate and scale 1.0, and stream at the tablet's native mode with the app fullscreen, or the reading is biased. Repeat and report the range. First result: 33-83 ms, median ~65-75 ms (see `spikes/s3-android-decode/README.md`). An optional later improvement is a photodiode rig.
- **Frame pacing:** with the evdi output extended, run a synthetic source directly on that output, for example `SDL_VIDEO_FULLSCREEN_DISPLAY=1 ffplay -f lavfi -i 'testsrc2=size=1280x720:rate=120' -fs -an` (adjust the SDL display index if needed). Compare two `libretab status` snapshots 10 seconds apart: the 120 fps source should produce about 600 new frames and no repeats, `rate=30` should produce about 300 new frames and 300 repeats, and stopping the source should produce no new frames and about 60 repeats/s. This checks content pacing, not just the tablet's decoder counter. Do **not** move test windows with `workspace.sendClientToScreen(window, workspace.screens[index])`: on KWin 6.8.3 that crashed in `Window::sendToOutput` on the evdi output (B-070). SDL's fullscreen-display selection or `kscreen-doctor` mirroring needs no unsafe scripting call.
- **Component timing:** `libretab status` reports rolling p50/p95 for the host stages (`capture`, `encode`, `queue`, `send`) over the last 128 encoded frames. `capture` is the wait for the display backend to deliver a frame, so on evdi it is dominated by the compositor's commit rate rather than the pixel copy: a p50 near 20 ms there, with encode well under 10 ms, means the stream cannot exceed ~50 fps no matter how fast the encoder is. Measured 2026-12-03: a 60 Hz virtual output commits at ~50 fps and a 165 Hz one at ~120 fps, independent of resolution, because KWin's synchronous evdi commit copy is counted in every frame interval (ADR-0026, `docs/bench/2026-12-03-evdi-capture-rate.md`). `just evdi-rate` measures the cadence directly. The tablet's receive/decode/present times are not reported back yet; the protocol already reserves `Stats` for them (`docs/PROTOCOL.md`).
- **Encoders:** NVENC, VAAPI, QSV paths measured separately, and on both GPUs, because of hybrid graphics.
- **Wi-Fi:** on the Tab S6 Lite and the dev laptop on the same access point, compare glass-to-glass latency, loss/stutter and reconnect time against ADB. Test the discovery path (`just cli devices` lists the tablet without `--wifi`), the manual `--wifi <addr>` fallback, and a DHCP address change (Wi-Fi off/on) followed by a new discovery and reconnect. Do not use a guest or corporate network for the first run; they usually block multicast and client-to-client traffic. **2026-12-13, Tab S6 Lite:** DNS-SD discovery (a `wifi:` row in `just cli devices`), a real evdi desktop at 2000x1200, the manual `--wifi <addr>` fallback with `--no-wifi`, and recovery after app and daemon restarts all passed; a killed app returned the daemon to idle in under a second (B-062, B-063). Turning the tablet's Wi-Fi off mid-stream now returns the daemon to idle in 16 s instead of leaving it `streaming` (B-064); turning it back on re-advertised the tablet and `libretab connect wifi:<addr>` resumed streaming. The router re-issued the same lease, so re-discovery and reconnect after an outage passed but a *changed* address is still unmeasured, as are glass-to-glass latency and loss/stutter against ADB over a long session.
- **Pen and touch:** record raw `MotionEvent` fields from the S Pen and compare with what the host injects. `adb shell input stylus motionevent DOWN 1000 600` (then `MOVE`, `UP`) drives the app's pen path without the stylus, which catches plumbing bugs but sets no pressure, tilt or distance. Keep motion going for more than 30 seconds as well, so the compositor layout/assignment refresh is covered (B-071); input must not pause while that worker refreshes. `just input-probe` creates the Linux devices, assigns them to the virtual output and prints that output's rectangle; `--gesture` injects a stroke and a two-finger tap, `--pen-only`/`--touch-only` isolate one device, `--at X,Y` taps one raw coordinate, `--delay` leaves the devices alive before injecting and `--hold` after, for `libinput list-devices` and `udevadm info`. It needs the evdi output enabled and has no automated assertion. The observable is `qdbus6 org.kde.KWin /KWin activeOutputName`: activate a window on the laptop panel, inject, and it must switch to `DVI-I-1` (a tablet tip press does not activate windows, so the active window is not a usable signal). On the S Pen, also confirm pressure, tilt and hover distance arrive at the host in the same order and magnitude.
- Record results in a dated file under `docs/bench/` (raw captures stay out of git) and compare to the targets in SCOPE.md. Real defects found go in the bug ledger, `docs/BUGS.md`.

## CI gates

On every push to `main` and every PR (GitHub Actions; check results with `gh run list` / `gh run watch`):

- `cargo fmt --check`, `cargo clippy -D warnings`, `cargo nextest`, `cargo deny check`, `cargo audit`
- ktlint, detekt, Android unit tests, Android lint
- Tier 1 simulated tablet suite
- Build the Linux bundle (`scripts/dist.sh`), extract it, and run `bin/libretab --help` plus `install.sh --help` from inside it
- `windows-2022`: the WDK toolchain (`ci-toolchain.ps1`), the IddCx driver build, the FFmpeg encoder tests (`ci-ffmpeg.ps1`) and the Windows `.zip` with the encoder and its DLLs; installing the driver and exercising the monitor still needs a VM (`just vm-driver win11 ...`)
- Fuzz targets built (and run briefly) for the framing parser

Scheduled (self-hosted runner on the dev machine, optional): Tier 2 VM suites and Tier 3 benchmarks.

## Review checklists for risky areas

- **Protocol/crypto:** no new unauthenticated path, nonces never reused, sizes bounded, no secrets in logs.
- **unsafe/FFI:** SAFETY comment on each block, ownership clear, error paths free resources.
- **Driver:** runs under Driver Verifier in the VM, no leaks, handles monitor arrival/removal repeatedly.
- **Hot path:** no unbounded queues, no blocking calls, no per-frame allocation that can be avoided.
