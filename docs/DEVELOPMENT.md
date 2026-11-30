# Development

Everything here is a starting point. Package names are as of writing; verify them on your system.

## Dev machine

- Primary: CachyOS (KDE Plasma, Wayland). Secondary: Windows 11 on the same machine (dual boot) for driver and Windows-host work.
- Hardware: Intel i7-14650HX, 16 GB RAM, Nvidia RTX 4050 + Intel iGPU. Test device: Samsung Galaxy Tab S6 Lite.
- 16 GB is tight for builds plus VMs. Run one VM at a time and close Android Studio when running Windows VMs.

## Linux setup

Install (Arch/CachyOS names, verify):

- Toolchain: `rustup` (stable, plus `clippy`, `rustfmt`), `just`, `git`, `github-cli` (`gh`), `cargo-deny`, `cargo-audit`, `cargo-nextest`, `cargo-fuzz` (needs nightly), `cargo-ndk`. Run `just check-tools` to see what is missing.
- Media: `ffmpeg` (with NVENC/VAAPI/QSV) plus its development headers (the `ffmpeg` package on Arch; `libavcodec-dev`, `libavformat-dev`, `libavutil-dev` on Debian/Ubuntu), `clang`/`libclang` for bindgen, `libva`, `libva-utils` (`vainfo`), Nvidia driver, `intel-media-driver`. The encoder backend is feature-gated, but `just lint` uses `--all-features`, so it needs the headers.
- Display/input/media: `evdi-dkms`, `v4l2loopback-dkms`, `pipewire`, `wireplumber`. Check kernel headers match the running kernel.
- Android: Android Studio or command-line SDK, NDK, `android-tools` (`adb`), JDK 17+.
- Optional: `qemu`, `libvirt`, `virt-manager`, `edk2-ovmf`, `swtpm` for the VM harness.
- Secure Boot: DKMS modules must be signed or Secure Boot disabled on the dev machine.

Permissions for development: add a udev rule giving your user access to `/dev/uinput` and the evdi device nodes (the package will install this later; until then use a local rule). Don't run the daemon as root.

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
| `just fmt` | Format Rust code |
| `just lint` | `fmt --check`, clippy (`-D warnings`), `cargo deny check` (+ Kotlin lint later) |
| `just test` | Unit tests (`cargo nextest`) |
| `just test-encode` | Encoder tests with the FFmpeg backend (needs FFmpeg development headers) |
| `just sim` | Integration tests against the simulated tablet |
| `just fuzz <target>` | Run a parser fuzz target (needs nightly; `framing` by default) |
| `just fuzz-smoke` | Short fuzz run of every target; part of `just ci` |
| `just android` | Build the Android app (debug) |
| `just ci` | Everything CI runs. Run before every push |
| `just bench` | Real-hardware benchmarks (stub for now) |
| `just dist` | Build release bundles: Linux `.tar.gz`, Windows `.zip` (stub for now) |
| `just vm-list` / `vm-test <vm> <suite>` / `vm-reset <vm>` / `vm-shell <vm> <cmd>` | VM harness (stubs until VMs are set up) |

Keep this table in sync with the `justfile`. Scripts live under `scripts/`.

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
- Async runtime: `tokio` in the daemon. Keep the capture/encode hot path off general-purpose async tasks where it matters; measure first.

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

- Linux: `.tar.gz` bundle. Windows: `.zip` bundle. Both built by `just dist` and by a GitHub Actions release workflow, attached to GitHub releases.
- Later: AUR, `.deb`, `.rpm`, and a Windows installer (see ROADMAP.md).
- Creating a tag or release is a maintainer decision.
- Release 1.0 happens when milestone M6 is complete.

## Working with AI agents

- `AGENTS.md` is the agent contract (this project uses the default opencode setup; there is no custom opencode configuration in the repo). Keep it short and accurate.
- Agents may commit and push straight to `main` and use `gh`. They must ask before any `sudo` command and before the other items in AGENTS.md's "Stop and ask first".
- Humans review everything, with extra care on: protocol, crypto, key storage, `unsafe`/FFI, the driver.
- Ask the agent to explain unfamiliar Rust/Kotlin/driver concepts when it introduces them; don't keep code you can't explain.

## Troubleshooting

Environment problems that are not product bugs go here (symptom, cause, fix). _None yet._
