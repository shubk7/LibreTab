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
`libretab-simclient` speaks the protocol like the Android app. It performs pairing and reconnect, advertises a configurable mode list, decodes (software) and validates frames, checks timestamps, and injects synthetic touch/pen events. It makes the full host pipeline testable in CI without Android.

What to cover: pairing success/mismatch/timeout, reconnect and fallback, key revocation, mode list to EDID, back-pressure and frame dropping, channel priority (input is not starved by a keyframe), malformed frames, version mismatch.

Current Tier 1 coverage (`crates/libretab-simclient/tests/tier1.rs`): pairing with matching codes, both Noise roles, reconnect with stored keys, control round-trip, a multi-chunk video frame, pair-over-ADB against a mock ADB server, and sender-queue priority (control and input overtake a video frame). Negative cases: a rejected pairing (user drops `PendingPairing`) closes the peer's session, a zero-length record is rejected both during the handshake and after it (injected by wrapping the peer's stream, since `Session` owns its transport), a silent peer surfaces the transport's read timeout instead of blocking forever, and reconnecting with a changed host key fails with `PeerKeyMismatch`. Version mismatch is covered in `libretab-proto` (`noise::tests::rejects_incompatible_protocol_version`) because the `Hello` is checked inside the handshake. Still to add: back-pressure/drop behavior over a real slow stream.

`crates/libretab-daemon/examples/evdi_encode_loop.rs` is the manual Tier 2 reproducer for encoder recreation (B-008): run it with `LD_LIBRARY_PATH` pointing at libevdi, then switch `DVI-I-1` between modes with `kscreen-doctor` while it captures and encodes.

`crates/libretab-daemon/tests/daemon_flow.rs` runs the whole daemon against a mock ADB server and a simulated tablet: `status`/`devices`, numeric-comparison pairing (the host and tablet codes must match), the FFmpeg pipeline actually sending H.264 packets, `Ping`/`Pong` and `KeyframeRequest` control handling, `Disconnect`, IK reconnect with the stored key, `Unpair`, and `Shutdown`. The trust store's own unit tests cover permission rejection and persistence; the daemon test covers revocation through IPC.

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

1. Create a throwaway overlay on the base image (`qemu-img create -f qcow2 -b <base> -F qcow2 <overlay>`), plus fresh UEFI NVRAM and TPM state copies where needed.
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

`error` means the harness itself failed (VM would not boot, timeout, setup missing), as distinct from `fail` (a product check failed). Don't treat `error` as a product bug, but do log real harness defects in BUGS.md (area `vm-harness`).

Recipes (the scripts are stubs until the runbook below has been followed):

```
just vm-list
just vm-test <vm> <suite>
just vm-reset <vm>
just vm-shell <vm> <command>      # run one command in the guest and print its output
```

#### VM setup runbook (for the agent)

Rules:
- **Set up lazily**, when a VM is first needed (Windows 11 before S4, KDE guest before the first Linux Tier 2 suite, emulator when app tests start). Don't build everything up front.
- **Ask the maintainer before every `sudo` command**, saying what it does and why.
- The maintainer supplies the Windows 11 ISO (path in the gitignored `scripts/vm/local.env`; ask if unset). Never download Windows images.
- Images and state live under `$LIBRETAB_VM_DIR` (default `~/.local/share/libretab-vms`), **outside the repo**. Commit only scripts, XML/answer-file templates and docs, so everything can be rebuilt.
- Never touch real disks, partitions or the host bootloader.
- Package names below are for Arch/CachyOS and need verifying. Resource plan on the 16 GB dev machine: Windows 4 vCPU / 6-8 GB RAM / 64 GB disk, Linux guest 4 vCPU / 4-6 GB RAM / 30 GB disk, one VM at a time, close Android Studio and the emulator first.

Steps:

1. **Preconditions.** `virt-host-validate qemu` must show KVM usable. Check free disk (about 120 GB for everything).
2. **Host packages (sudo).** Roughly: `qemu-desktop`, `libvirt`, `virt-install`, `edk2-ovmf`, `swtpm`, `dnsmasq`, `xorriso` (to build answer/seed ISOs). Windows guests also need the `virtio-win` driver ISO: download it from the official virtio-win project and verify its checksum.
3. **Enable libvirt (sudo).** Enable and start the libvirt daemon/socket, start the `default` network, add the user to the `libvirt` group, then the maintainer logs out and in. Verify `virsh -c qemu:///system list --all` works without sudo.
4. **Create the layout and an SSH key.** `$LIBRETAB_VM_DIR/{iso,base,overlays,ssh,logs}` and a dedicated ed25519 key in `ssh/`. Copy `scripts/vm/local.env.example` to `scripts/vm/local.env` and fill it in.
5. **Linux KDE guest.** Start from the official Arch Linux cloud image (qcow2) and a cloud-init seed ISO (user, SSH key). Provision: Plasma with SDDM autologin into a Wayland session, `sshd`, kernel headers, DKMS, `evdi-dkms` and `v4l2loopback-dkms` (the AUR build may need a helper inside the guest), runtime libraries for the host binaries. Smoke-check that the Plasma Wayland session is running and `/dev/dri` exists, then power off and mark the image read-only. Name: `kde`.
6. **Windows 11 guest.** UEFI (OVMF) **without Secure Boot** (test signing needs it off) and a software TPM 2.0 via `swtpm` (Windows 11 requires TPM and UEFI). Use an unattended install: a generated `autounattend.xml` (template in the repo, random password generated by the script and stored only in the gitignored local state) that loads virtio drivers (or fall back to SATA/e1000e), skips OOBE with a local account, enables the OpenSSH server, and runs `bcdedit /set testsigning on`. Verify over SSH that test signing is on, then power off and mark the image read-only. Name: `win11`. Unactivated Windows is fine for testing; licensing is the maintainer's responsibility.
7. **Android emulator.** With the Android SDK `cmdline-tools`: `sdkmanager` for `emulator`, `platform-tools` and an x86_64 system image, `avdmanager` to create a tablet-like AVD, run headless with KVM. Wrap in `scripts/android/` and add `just` recipes when needed.
8. **Replace the stubs** in `scripts/vm/` with real `list`, `test`, `reset`, `shell` implementations following the contract above. Put suites in `scripts/vm/suites/<vm>/<suite>.sh` (Linux) or `.ps1` (Windows), starting with a `smoke` suite per VM: Windows: driver installs and a monitor enumerates (query via PowerShell/PnP APIs); Linux: modules load and the output appears (for example via `kscreen-doctor`). **(verify the exact checks in the spikes.)**
9. **Validate.** Run `just vm-test <vm> smoke` twice. Both runs must behave identically, and afterwards `virsh list --all` and the overlay directory must be empty. Fix harness bugs, log them in BUGS.md, and update `docs/DEVELOPMENT.md` and the `justfile` table.

### Tier 3: measurement on real hardware
- **Glass-to-glass latency:** mirror the laptop panel onto the evdi output (`kscreen-doctor output.DVI-I-1.mirror.eDP-1`), open `spikes/s3-android-decode/latency-clock.html` fullscreen on the host, and photograph the host screen and the tablet in one frame. Read the host time and the tablet time and take the difference; a bright page keeps the camera exposure short so the millisecond digits stay sharp. Put both outputs at the same refresh rate and scale 1.0, and stream at the tablet's native mode with the app fullscreen, or the reading is biased. Repeat and report the range. First result: 33-83 ms, median ~65-75 ms (see `spikes/s3-android-decode/README.md`). An optional later improvement is a photodiode rig.
- **Component timing:** `libretab status` reports rolling p50/p95 for the host stages (`capture`, `encode`, `queue`, `send`) over the last 128 encoded frames. `capture` is the wait for the display backend to deliver a frame, so on evdi it is dominated by the compositor's commit rate rather than the pixel copy: a p50 near 20 ms there, with encode well under 10 ms, means the stream cannot exceed ~50 fps no matter how fast the encoder is. Measured 2026-12-03: a 60 Hz virtual output commits at ~50 fps and a 165 Hz one at ~120 fps, independent of resolution, because KWin's synchronous evdi commit copy is counted in every frame interval (ADR-0026, `docs/bench/2026-12-03-evdi-capture-rate.md`). `just evdi-rate` measures the cadence directly. The tablet's receive/decode/present times are not reported back yet; the protocol already reserves `Stats` for them (`docs/PROTOCOL.md`).
- **Encoders:** NVENC, VAAPI, QSV paths measured separately, and on both GPUs, because of hybrid graphics.
- **Pen:** record raw `MotionEvent` fields from the S Pen and compare with what the host injects.
- Record results in a dated file under `docs/bench/` (raw captures stay out of git) and compare to the targets in SCOPE.md. Real defects found go in the bug ledger, `docs/BUGS.md`.

## CI gates

On every push to `main` and every PR (GitHub Actions; check results with `gh run list` / `gh run watch`):

- `cargo fmt --check`, `cargo clippy -D warnings`, `cargo nextest`, `cargo deny check`, `cargo audit`
- ktlint, detekt, Android unit tests, Android lint
- Tier 1 simulated tablet suite
- Build the Linux bundle (`scripts/dist.sh`), extract it, and run `bin/libretab --help` plus `install.sh --help` from inside it
- Build the Windows driver in CI (build only; installing it needs a VM)
- Fuzz targets built (and run briefly) for the framing parser

Scheduled (self-hosted runner on the dev machine, optional): Tier 2 VM suites and Tier 3 benchmarks.

## Review checklists for risky areas

- **Protocol/crypto:** no new unauthenticated path, nonces never reused, sizes bounded, no secrets in logs.
- **unsafe/FFI:** SAFETY comment on each block, ownership clear, error paths free resources.
- **Driver:** runs under Driver Verifier in the VM, no leaks, handles monitor arrival/removal repeatedly.
- **Hot path:** no unbounded queues, no blocking calls, no per-frame allocation that can be avoided.
