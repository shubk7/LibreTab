# Development

Everything here is a starting point. Package names are as of writing; verify them on your system.

## Dev machine

- Primary: CachyOS (KDE Plasma, Wayland). Secondary: Windows 11 on the same machine (dual boot) for driver and Windows-host work.
- Hardware: Intel i7-14650HX, 16 GB RAM, Nvidia RTX 4050 + Intel iGPU. Test device: Samsung Galaxy Tab S6 Lite.
- 16 GB is tight for builds plus VMs. Run one VM at a time and close Android Studio when running Windows VMs.

## Linux setup

Install (Arch/CachyOS names, verify):

- Toolchain: `rustup` (stable, plus `clippy`, `rustfmt`), `just`, `git`, `github-cli` (`gh`), `cargo-deny`, `cargo-audit`, `cargo-nextest`, `cargo-fuzz` (needs nightly), `cargo-ndk`. Run `just check-tools` to see what is missing.
- Media: `ffmpeg` (with NVENC/VAAPI/QSV) plus its development headers (the `ffmpeg` package on Arch; `libavcodec-dev`, `libavformat-dev`, `libavutil-dev` on Debian/Ubuntu), `clang`/`libclang` for bindgen, `libva`, `libva-utils` (`vainfo`), Nvidia driver, `intel-media-driver`. The encoder backend is feature-gated; `just lint` uses `--all-features` and `libretabd` enables it by default, so both need the headers. Build the daemon with `--no-default-features` for a protocol-only binary.
- Dashboard: `fontconfig` (the `fontconfig` package on Arch, `libfontconfig1-dev` on Debian/Ubuntu) because Slint's renderer links it; run the dashboard with `just gui`.
- Display/input/media: `evdi-dkms`, `v4l2loopback-dkms`, `pipewire`, `wireplumber`. Check kernel headers match the running kernel.
- Android: Android Studio or command-line SDK, NDK, `android-tools` (`adb`), JDK 17+.
- Optional: `qemu`, `libvirt`, `virt-manager`, `edk2-ovmf`, `swtpm` for the VM harness.
- Secure Boot: DKMS modules must be signed or Secure Boot disabled on the dev machine.

Permissions for development: `/dev/uinput` is root-only unless a udev rule grants access. A system-wide install (`install.sh --prefix /usr/local`) places the bundled rule; for a source checkout, run what the bundle would run:

```bash
sudo install -m644 packaging/linux/60-libretab.rules /etc/udev/rules.d/
sudo udevadm control --reload && sudo udevadm trigger --subsystem-match=misc
```

`libretab doctor` warns when the node is not writable. Evdi nodes are usable by the seat user through logind's ACL when the module pre-creates them. Don't run the daemon as root.

## Windows setup

- Visual Studio (Desktop C++ workload) + Windows SDK + **WDK** matching versions.
- Rust with the MSVC toolchain.
- Do driver work inside a VM with test signing enabled (`bcdedit /set testsigning on`). Never enable test signing on the machine you daily-drive without understanding the consequences.

## Repository

See `docs/ARCHITECTURE.md` for layout. **`just` is the single entry point** for commands; run `just` to list them.

| Recipe | Purpose |
|---|---|
| `just check-tools` | Verify required/recommended tools are installed |
| `just build` | `cargo build --workspace` |
| `just daemon` | Run `libretabd` (fake display by default); extra args are passed through |
| `just cli` | Run the `libretab` CLI; extra args are passed through |
| `just gui` | Run the Slint dashboard; extra args are passed through |
| `just fmt` | Format Rust code |
| `just lint` | `fmt --check`, clippy (`-D warnings`), `cargo deny check` (+ Kotlin lint later) |
| `just check-windows` | Type-check the Windows-only host library and `swdevice` example for `x86_64-pc-windows-msvc` (no Windows linker needed) |
| `just test` | Unit and integration tests (`cargo nextest`), including the daemon flow against the simulated tablet |
| `just test-encode` | Encoder tests with the FFmpeg backend (needs FFmpeg development headers) |
| `just sim` | Integration tests against the simulated tablet |
| `just evdi-test` | Tier 2: create an evdi output and capture frames on the real desktop (needs the module loaded; not part of CI) |
| `just evdi-rate` | Tier 3: measure the compositor's commit cadence on an evdi output (release build; needs the module loaded and a mirrored/moving desktop) |
| `just input-probe` | Tier 3: create the uinput pen/touch devices, assign them to the virtual output and read it from the real compositor (`--gesture` injects a stroke and a two-finger tap; `--pen-only`/`--touch-only` isolate one device; `--at X,Y` taps one raw point; needs the evdi output enabled) |
| `just evdi-patch` | Build the required pageflip-at-commit evdi module and libevdi from the vendored patch (loading it needs root) |
| `just evdi-stock` | Build unmodified stock evdi + libevdi into `target/evdi-stock`, the baseline for capture-rate comparisons |
| `just kwin-patch` | Build a KWin with the evdi GPU-rendering fix into `target/kwin-patched` (not part of CI; needs KWin build deps) |
| `just android-rust` | Build `liblibretab_android.so` and generate the UniFFI Kotlin bindings (extra ABIs as arguments, e.g. `just android-rust arm64-v8a x86_64`) |
| `just android` | Build the Android debug APK (runs `android-rust` first) |
| `just android-test` | Kotlin lint (ktlint, detekt) and JVM unit tests |
| `just fuzz <target>` | Run a parser fuzz target (needs nightly; `framing` by default) |
| `just fuzz-smoke` | Short fuzz run of every target; part of `just ci` |
| `just ci` | Everything CI runs. Run before every push |
| `just bench` | Real-hardware benchmarks (stub for now) |
| `just dist` | Build the Linux release bundle into `dist/` |
| `just dist-windows` | Build the Windows `.zip` bundle into `dist/` (run on Windows with the WDK toolchain) |
| `just vm-setup <vm>` / `vm-list` / `vm-test <vm> <suite>` / `vm-reset <vm>` / `vm-shell <vm> <cmd>` / `vm-dev <vm> [cmd]` / `vm-toolchain <vm>` / `vm-driver <vm> [stage]` / `vm-freeze <vm>` | VM harness (see `docs/TESTING.md`; only `win11` is set up so far). `vm-dev` is a persistent guest for driver work; `vm-driver` builds, installs and tests the IddCx driver, including the unprivileged `helper` path; `vm-freeze` recovers a kept setup VM |

Keep this table in sync with the `justfile`. Scripts live under `scripts/`.

### Running the daemon and CLI

Two terminals. The daemon runs in the foreground and owns the IPC socket; the
CLI connects to it.

Terminal 1, daemon (leave it running):

```
just daemon                              # fake display: generated test pattern
just daemon --display evdi               # real desktop: a second virtual monitor
                                         # (export LD_LIBRARY_PATH first, see below)
```

Terminal 2, CLI:

```
just cli status                          # daemon, session, paired tablets
just cli devices                         # tablets visible over ADB and Wi-Fi
just cli pair                            # show the code, press y when it matches
just cli connect                         # start streaming to a paired tablet
just cli --wifi 192.168.1.5:45123 pair     # pair over Wi-Fi using the address in the app
just cli --wifi 192.168.1.5:45123 connect
just cli disconnect
just cli unpair "Galaxy Tab S6 Lite"
just cli settings                        # bitrate and keyframe interval
just cli settings --bitrate-mbps 25      # change one value; applies next session
just cli shutdown                        # stop the daemon
just cli doctor                          # check modules, permissions, ADB, store
```

Terminal 2 can instead run `just gui`: the dashboard shows the same daemon
state, pairs a tablet from a list, and prints the six-digit code with
Accept/Reject buttons. It refreshes once a second and works without a running
daemon. It also puts a StatusNotifierItem in the tray (state, Open dashboard,
Disconnect, Quit); `just gui --tray` starts hidden so it can be autostarted
with the session, and closing the window then hides it until Quit.

`doctor` works without the daemon and changes nothing: it reports the session
type and compositor, the evdi module and whether this user can add nodes,
`libevdi`, DRM nodes and their readability, the data directory permissions,
the settings file, whether the daemon is running, and whether ADB sees a
tablet. Every failure
names the fix, and the command exits non-zero if anything blocking is wrong,
so it is the first thing to run when a stream will not start.

Pairing shows a 6-digit code in the CLI and in the Android app; both sides must
accept (CLI: `y`, app: **Accept**). If the CLI is killed while the app already
accepted, the tablet is half-paired: tap **Pair new host** in the app and pair
again (B-009). The app must be open and listening on `localabstract:libretab`
before `just cli connect`, because the host side dials out over ADB.

For Wi-Fi, open the app first: it binds an ephemeral TCP port, advertises
`_libretab._tcp` and shows an address like `192.168.1.5:45123` under
**Waiting for the host**. The daemon browses for the service, so `just cli
devices` lists `wifi:192.168.1.5:45123` and `just cli pair`/`connect` accept
that selector. `--wifi <ADDR>` works without discovery and is the fallback when
the network blocks multicast (many guest and corporate Wi-Fi networks do). Put
both devices on the same network and allow inbound TCP to the app; the traffic
is Noise-encrypted, so the network does not need to be trusted. A Wi-Fi
reconnect needs the tablet's key before the handshake; the mDNS `fp` record
supplies it. Without `fp` (manual address, discovery disabled) the daemon uses
the key when exactly one tablet is paired and otherwise asks you to pair.
`just daemon --no-wifi` turns discovery off entirely.

A tablet that already trusts a different host key (reinstalled host, new
`--data-dir`, or the test directory from a previous session) cannot be
reconnected: the app shows **Host not trusted**. Tap **Pair new host** there
and then `pair` again from the host.

Arguments go directly after the recipe name; do not add `--` (with just 1.59 it becomes a literal argument the binary rejects). For example: `just cli --socket /tmp/libretab.sock status` or `just daemon --data-dir /tmp/libretab-data`.

Use a release build for anything timing-related (`cargo build --release`, then
run `./target/release/libretabd`), because debug builds encode far slower.

While streaming, `just cli status` also prints rolling p50/p95 timings for the
host stages (`capture`, `encode`, `queue`, `send`) over the last 128 encoded
frames. `capture` is the wait for a compositor frame, so it is roughly the
frame period: if it sits near 20 ms while encode is a few milliseconds, the
display backend is the limit, not the encoder. See "Component timing" in
TESTING.md.

`libretabd` stores `host.key`, `peers.bin` and `config.toml` under `$XDG_DATA_HOME/libretab` (or `~/.local/share/libretab`) with owner-only permissions, and listens on `$XDG_RUNTIME_DIR/libretab/daemon.sock`. Override with `--data-dir`, `--socket` and `--adb HOST:PORT`; `--no-wifi` disables LAN discovery. The CLI takes `--socket`, `--serial` and `--wifi HOST:PORT`. Logs go to stderr and are controlled by `RUST_LOG` (default `info`); never log pairing codes or keys.

`config.toml` holds the user-editable streaming settings (ADR-0025):
`bitrate_mbps` (1-100), `keyframe_seconds` (1-30) and `duplicate_idle_frames`
(boolean, default `true`). Edit it with a text editor, `libretab settings
--bitrate-mbps 25 --duplicate-idle-frames false`, or the dashboard's Streaming
settings panel; all three write the same file through the daemon. Missing
fields keep their defaults and unknown fields are an error, so a typo does not
silently do nothing. Changes apply when the next session starts, not to a
stream that is already running.

`duplicate_idle_frames` is the real-monitor cadence (ADR-0028): when the screen
is static, the pipeline re-sends the last frame at the stream rate instead of
going silent, so the tablet receives a continuous 60 Hz signal. It costs
continuous encoder/decoder work; turn it off for maximum battery life. It does
not make a low-fps source smoother or reduce glass-to-glass latency.

`--display` picks the backend: `fake` (default, generated frames), `evdi` (a real virtual monitor on Linux) or `iddcx` (the IddCx monitor through `libretab-display-host` on Windows). Everything else in the path (ADB, Noise, FFmpeg, queue, IPC, trust store) is production code regardless of the backend. On Windows the daemon reaches its clients over `\\.\pipe\LibreTabDaemon`; `LIBRETAB_SOCKET` still overrides the name.

### evdi on the dev machine

`EvdiBackend` loads `libevdi.so.1` with `dlopen`, so nothing needs to be installed at build time and CI stays green. To test against the real desktop:

```
# Build the required patched evdi v1.15.1 (clang-built CachyOS kernel; see
# packaging/evdi/README.md and ADR-0027). `just evdi-stock` builds the
# unmodified baseline for measurements.
just evdi-patch
sudo insmod target/evdi-patched/module/evdi.ko initial_device_count=1

# Tell dlopen where the library is, then run the backend or the daemon.
export LD_LIBRARY_PATH=$PWD/target/evdi-patched/library
just evdi-test
cargo run -p libretab-display --example evdi_capture -- 10 /tmp/frame.ppm
just evdi-rate 15 2000x1200@60        # release build; prints the commit cadence
just daemon --display evdi
```

`initial_device_count=1` pre-creates a node, because creating one at runtime needs root (`/sys/devices/evdi/add` is `0600 root:root`); systemd-logind then grants the seat user access to `/dev/dri/cardN`. The packaging decision for this is still open (R-013).

`kscreen-doctor -o` shows the new `DVI-I-1` output with the tablet's modes while a session is connected. Unload with `sudo rmmod evdi` when done.

The patched module is required because stock evdi caps a 60 Hz output at ~50 fps (ADR-0026). `packaging/evdi/README.md` explains what the patch changes, the scanout-buffer risk and how to remove it (ADR-0027). `just evdi-stock` builds the stock baseline if you need to compare. The daemon must use `libevdi` from the same build as the module.

KWin 6.7+ also composites evdi with llvmpipe unless it is patched; `just kwin-patch` builds a KWin that pairs the display-only platform device with the internal GPU (ADR-0030, `packaging/kwin/README.md`).

Two measurement notes for rate debugging (`docs/bench/2026-12-03-evdi-capture-rate.md` has the full numbers): the capture rate tracks the desktop workload (full-screen 60 fps content 62-65 fps, a spinning GL window 47-57, small terminal damage ~26 — KWin misses vblank deadlines on sporadic damage), and `evdi_rate`'s own output is not a valid proxy unless KWin has enabled it; measure inside a real `libretabd` session. To time the encoder alone (convert + encode, worst-case input), run `cargo run --release -p libretab-encode --features ffmpeg --example bench_encode`.

Mirroring has a KWin 6.8.3 caveat (B-012): if the mirrored laptop output switches to a mode whose width *and* height both differ from the evdi output's mode (for example 1920x1080 or 1280x720 while the virtual output is 2000x1200), KWin stops committing frames to the virtual output and the stream freezes until the mode changes again. Modes that share one dimension keep working (1920x1200 or 1600x1200 against 2000x1200, 1280x720 against 1280x800). For mirroring, give the virtual output a matching mode in the display settings, or use an extended layout instead.

### Android app

Needs the Android SDK (platform 35, build-tools), an NDK, `cargo-ndk` and the Rust Android targets:

```
sdkmanager "platforms;android-35" "ndk;28.2.13676358"
cargo install cargo-ndk --locked
export ANDROID_HOME=$HOME/Android/Sdk      # or set ANDROID_NDK_HOME directly

just android-rust                          # native lib + generated Kotlin bindings
just android                               # android/app/build/outputs/apk/debug/app-debug.apk
just android-test                          # ktlint, detekt, JVM unit tests
adb install -r android/app/build/outputs/apk/debug/app-debug.apk
```

`android/app/src/main/jniLibs/` and `android/app/src/main/java/uniffi/` are generated and gitignored; regenerate them with `just android-rust` after changing the Rust API. The Gradle wrapper is committed. AGP 9 has built-in Kotlin support, so the build does not apply the `kotlin-android` plugin.

The app listens on `localabstract:libretab`; enable developer options and USB debugging on the tablet, then pair from the host with `just cli pair`. It also starts a Wi-Fi listener on an ephemeral TCP port and advertises `_libretab._tcp` with the device name and public key; the status line shows the `ip:port` to use when mDNS is blocked. Wi-Fi needs no developer options, only the app open and both devices on the same network.

### Setting up `just` and `gh`

```
sudo pacman -S just github-cli     # CachyOS / Arch
just --version
gh auth login                      # once; the agent uses gh for CI status and releases
just check-tools                   # should list what else to install
```

Optional shell completions: `just --completions zsh` (or `bash`, `fish`). A `justfile` is found from any subdirectory of the repo.

## Conventions

**Commits and branches**
- Conventional Commits. Small commits, one concern each.
- The maintainer (and the agent) commit and push directly to `main`, which must always be green: run `just ci` before every push and check CI afterwards. External contributors use pull requests.
- DCO sign-off (`git commit -s`) is requested (see CONTRIBUTING.md).

**Rust**
- Stable toolchain, pinned in `rust-toolchain.toml`.
- `clippy -D warnings`; no `unwrap`/`expect` in non-test code without justification.
- `unsafe` isolated in small modules, each block with `// SAFETY:`.
- `thiserror` in libraries, `anyhow` in binaries. `tracing` for logs.
- Async runtime: none yet. The daemon and session path are synchronous (one IPC request at a time, one reader and one writer thread per session) so the capture/encode hot path stays free of runtime scheduling. Introduce `tokio` only where it removes real complexity, and measure first.

**Kotlin**
- ktlint + detekt. Coroutines; no work on the main thread beyond UI.
- Protocol and crypto come from the shared Rust crate through UniFFI. Do not reimplement them in Kotlin.

**C++ (driver)**
- Minimal, RAII, no exceptions crossing driver boundaries. Run Microsoft code analysis. Test in a VM.

**Dependencies**
- Prefer well-maintained crates. `cargo deny` enforces licenses (GPLv3-compatible only), advisories and duplicate versions.
- Pin versions; update deliberately.

**Logging and privacy**
- No keys, pairing codes or personal data in logs. No telemetry.

## Spikes

For risky areas, write a time-boxed spike under `spikes/<name>/` with a short README: question, method, result, recommendation. Spike code is throwaway and is never imported by real code. Record decisions in `docs/DECISIONS.md` and update risk status (or add new risks) in the "Known risks" table in `docs/ROADMAP.md`. Real defects found along the way go in the bug ledger, `docs/BUGS.md`. The first six are listed in ROADMAP.md.

## Git, `.gitignore` and reproducibility

- Rule for `.gitignore`: ignore anything a documented command can regenerate (build output, caches, logs, VM images, `dist/`). Commit everything needed to reproduce a build: `Cargo.lock`, `rust-toolchain.toml`, the Gradle wrapper, scripts, CI workflows, `*.example` templates, docs.
- Never commit secrets, signing keys, ISOs or VM disks. Machine-specific settings go in gitignored files with an `*.example` template (for example `scripts/vm/local.env`).
- Update `.gitignore` in the same commit that introduces a new kind of generated file.
- Check: a fresh clone plus the steps in this document must build and test.
- `.gitattributes` keeps LF line endings in the repo (CRLF only for Windows-specific files).

## Keeping tooling current

Whoever hits a missing or wrong step adds or fixes the recipe/script in the same change and updates the table above. Scripts: bash for Linux, PowerShell under `scripts/windows/`, invoked through `bash`/`pwsh`, idempotent, `set -euo pipefail`. See AGENTS.md.

## Releases

- Linux: `.tar.gz` bundle, built by `just dist` (`scripts/dist.sh`) and attached to every CI run. It contains the daemon, the CLI, the dashboard, a systemd user unit, a desktop entry with its icon, and `install.sh`/`uninstall.sh`; the udev rules join with the input milestone.
- `v*` tags run `.github/workflows/release.yml`, which rebuilds the bundle, refuses a tag that disagrees with the workspace version, and attaches the archive to the GitHub release (`gh release create`, notes generated from commits). Test the job without publishing by running `gh workflow run release.yml` on `main`: it builds and uploads the workflow artifact and skips the release steps.
- Windows: `.zip` bundle from `just dist-windows` (`scripts/windows/dist.ps1`), built and checked in the Windows VM (`just vm-driver win11 dist`); `just vm-driver win11 installer` runs the bundle's own `install.ps1` and `uninstall.ps1` and verifies the installed helper, device and doctor. It contains the daemon, CLI, dashboard, privileged helper, the test-signed driver package and certificate, `install.ps1`, `uninstall.ps1` and a README. CI's `Windows (IddCx driver and bundle)` job builds the driver, the encoder and the bundle on `windows-2022` (`ci-toolchain.ps1` for the WDK, `ci-ffmpeg.ps1` for FFmpeg and libclang) and runs the FFmpeg encoder tests; the release workflow attaches the `.zip` next to the Linux `.tar.gz` for `v*` tags. The driver is still test-signed.
- Later: AUR, `.deb`, `.rpm`, and a Windows installer (see ROADMAP.md).

### Windows encoder toolchain

`libretabd` links FFmpeg dynamically on Windows. To build the encoder (and so a
bundle that can actually stream) you need:

- FFmpeg **n9.1** shared (headers, MSVC import libraries, DLLs) from
  BtbN/FFmpeg-Builds, unpacked somewhere with `include\`, `lib\`, `bin\`.
  `FFMPEG_DIR` points at it. Do not use the `master` package: it already has
  codec IDs that `ffmpeg-next` 9.1 does not cover (`AV_CODEC_ID_PCM_PAMF`).
- libclang for bindgen (`LIBCLANG_PATH`, e.g. `C:\Program Files\LLVM\bin`).
- `dist.ps1` then copies the FFmpeg DLLs from `FFMPEG_DIR\bin` into the bundle,
  because a target machine has no FFmpeg on `PATH`. Without `FFMPEG_DIR` an
  encoder-enabled `dist.ps1` run stops with an explanation; `-NoFfmpeg` is the
  packaging-only escape hatch (used by the VM `dist` stage).

`scripts/windows/ci-ffmpeg.ps1` does all of this on a clean runner, and also
works locally. Publishing a bundle with those DLLs redistributes FFmpeg, so
offer the corresponding sources too (see `packaging/windows/README.md`).
- Creating a tag or release is a maintainer decision.
- Release 1.0 happens when milestone M6 is complete.

## Working with AI agents

- `AGENTS.md` is the agent contract (this project uses the default opencode setup; there is no custom opencode configuration in the repo). Keep it short and accurate.
- Agents may commit and push straight to `main` and use `gh`. They must ask before any `sudo` command and before the other items in AGENTS.md's "Stop and ask first".
- Humans review everything, with extra care on: protocol, crypto, key storage, `unsafe`/FFI, the driver.
- Ask the agent to explain unfamiliar Rust/Kotlin/driver concepts when it introduces them; don't keep code you can't explain.

## Troubleshooting

Environment problems that are not product bugs go here (symptom, cause, fix).

- **CI Android job: `Plugin [id: 'org.jetbrains.kotlin.plugin.compose'] was not found` while every other job passes.** Seen three times on 2026-12-03 from the same runner pool, while the plugin resolved from a fresh Gradle home on the dev machine. Maven Central rate-limits GitHub-hosted runner addresses with 403/429, which Gradle reports as a missing artifact. The Android build now asks Google's official Maven Central mirror first and caches Gradle in CI; if it still happens, re-run the failed jobs (`gh run rerun <id> --failed`) and check `--info` output for the HTTP status before changing versions.
- **`sudo rmmod evdi` fails with `Module evdi is in use` after a measurement, even though the virtual output is gone.** Seen on 2026-12-03: Xwayland had `/dev/dri/card2` open because it enumerates every DRM card, so the module refcount stayed at 4. The output itself is gone and the desktop is unaffected; leave the module loaded until the next logout/reboot, or stop the Xwayland session. Do not use `rmmod -f`.
- **Killing Xwayland does not release the card for an in-session module swap.** Also seen on 2026-12-03: `pkill -x Xwayland` freed the card for well under a second — KWin respawned Xwayland within ~200 ms and it re-opened `/dev/dri/card2` before an `rmmod` could run, even from a single privileged `sudo bash -c 'pkill …; rmmod …'`. Plan module changes for the moment after a boot (load the wanted module before the first session); swapping later needs a logout/reboot.
- **`insmod: ERROR: could not insert module …: Invalid module format` after a system update.** Seen on 2026-12-04: the rolling update shipped kernel 7.3.7-2 while the evdi modules under `target/` were built the day before against 7.3.6-3, and a module only loads into the kernel release it was built for. Rebuild the patched module (and the stock baseline if you use it) after every kernel update and before loading; the build script compares the built vermagic with `uname -r` and warns about a mismatch. Note the reboot subtlety: updating the kernel but staying on the old one makes a fresh build target the *new* headers, so it will not load until you reboot either.
- **Windows driver build logs `INF verification exception: Unable to load DLL 'x86\InfVerif.dll'`.** WDK 26100 ships InfVerif only for x64/arm64 while the MSBuild task still probes an x86 path. MSBuild exits 0 and the package is complete; the install script regenerates and signs the catalog anyway. No action needed (B-041).
- **`just vm-driver win11 check` times out with "display check produced no output".** The probe reads and changes displays, which only exist in the interactive console session; SSH runs in session 0. The dev overlay must autologon (see the runbook above) and the check runs from a scheduled task. If it still fails, RDP in and run `C:\libretab-check-display.ps1` by hand.
- **Creating the Windows software device fails with `0x80070005` / `E_ACCESSDENIED`.** `SwDeviceCreate` requires administrator access, even after the driver package is staged. The VM harness uses an elevated scheduled task; do not run `swdevice.exe` from a limited shell. In production that call belongs to `libretab-display-host` (ADR-0034).
- **The Windows dashboard exits with "The FemtoVG renderer requires an OpenGL 2.0 driver".** The dev VM's QXL/virtio display has no OpenGL 2.0 driver, and RDP sessions often do not either. `libretab-gui` selects Slint's software renderer on Windows by default; only override it with `SLINT_BACKEND=winit-femtovg` on a machine with a real GPU driver. `just vm-driver win11 gui` exercises the default.
- **`just vm-driver win11 helper` says "the display helper did not start".** The helper runs from the highest-privilege interactive task `LibreTabDisplayHost`; a previous run can leave that task `Running` with no process while its logon session is torn down, and `Start-ScheduledTask` then does nothing. Unregister the task and kill any lingering `libretab-display-host`/`powershell` instances, then rerun. `C:\libretab-helper.log` holds the helper's output, and `Get-ScheduledTaskInfo` shows `LastTaskResult` (267009 means still running).
- **`just vm-driver win11 frames` reports "the frame ring delivered too few frames".** A static desktop produces no new frames by design (the driver skips idle re-presents, ADR-0033), so the animated window must actually be on the virtual display. The stage runs `animate-desktop.ps1` in the console session; if the window is missing (for example because the session is locked or the script failed), the capture sees only the first frame. RDP in and run `C:\libretab-animate-desktop.ps1 -Seconds 60` to watch it; the harness fails (rather than passes) on a silent animation since B-053.
