# AGENTS.md

Instructions for AI coding agents (opencode or any tool that reads AGENTS.md). Humans: this is also a short orientation to the repo.

## Project

LibreTab is a GPLv3 app that turns an Android tablet into a PC companion: secondary display, touch/pen input, camera/mic/speakers, drawing tablet, stream deck. Host on Windows 11 and Linux (Wayland only), client on Android. Repo: https://github.com/shubk7/LibreTab

Priorities, in order: **correctness and security, performance (latency), consistency across OSes, then features.** Read `docs/SCOPE.md` for the full list. Version 1.0 is reached when milestone M6 is complete (`docs/ROADMAP.md`).

Maintainer context: the maintainer is new to Rust, Kotlin and driver development, and reviews everything. Prefer clear, idiomatic code over clever code. Explain non-obvious `unsafe`, FFI and platform-API usage in comments (the *why*, not the *what*). When you introduce an unfamiliar concept, explain it briefly in the commit message or your reply.

Dev machine: CachyOS (KDE Plasma, Wayland) as the primary environment, Windows 11 dual boot, 16 GB RAM, Intel iGPU + Nvidia dGPU, Samsung Galaxy Tab S6 Lite. Details in `docs/DEVELOPMENT.md`.

## Stack and layout (proposed; see docs/ARCHITECTURE.md)

| Path | What | Language |
|---|---|---|
| `crates/libretab-proto` | Framing, Noise, messages. Shared with Android via UniFFI | Rust |
| `crates/libretab-core` | Session, transports, pipelines | Rust |
| `crates/libretab-display` | `DisplayBackend` trait; evdi (Linux), IddCx client (Windows) | Rust |
| `crates/libretab-display-host` | Elevated Windows helper: owns the software device and frame ring, duplicates handles to the daemon (ADR-0034) | Rust |
| `crates/libretab-encode` | `Encoder` trait; FFmpeg backend | Rust |
| `crates/libretab-input` | uinput (Linux), pointer injection (Windows) | Rust |
| `crates/libretab-media` | Virtual camera and audio | Rust |
| `crates/libretab-daemon` / `-cli` / `-gui` | `libretabd`, `libretab`, Slint dashboard | Rust |
| `crates/libretab-simclient` | Simulated tablet for tests | Rust |
| `crates/libretab-android` | UniFFI bindings exposing the session to the Android app | Rust |
| `android/` | Tablet app (Compose UI, SurfaceView + MediaCodec) | Kotlin |
| `driver/windows/` | IddCx UMDF driver, kept minimal | C++ |
| `scripts/` | Helper scripts (called from the `justfile`) | bash / PowerShell |
| `spikes/` | Throwaway experiments | any |

If the real layout diverges, update this table and `docs/ARCHITECTURE.md` in the same commit.

## Commands: use `just`

The `justfile` is the single entry point. Run `just` to list recipes. Key ones:

- `just check-tools`: verify required tools are installed.
- `just fmt`, `just lint`, `just test`, `just sim`: format, lint, unit tests, simulated-tablet tests.
- `just ci`: everything CI runs. **Run it before every push.**
- `just vm-test <vm> <suite>`: run a suite in a clean VM; prints one JSON result (`docs/TESTING.md`).
- `just dist`: build release bundles.

If a recipe is a stub or missing, implement it (see "Keep tooling current").

## Git, GitHub and `.gitignore`

- You may commit and **push straight to `main`**. Do not open PRs for your own work. Use the `gh` CLI for GitHub tasks (CI status, issues, releases). If `gh auth status` fails, ask the maintainer to run `gh auth login`.
- Commits: small, one concern each, Conventional Commits (`feat:`, `fix:`, `docs:`, `test:`, `refactor:`, `chore:`), signed off (`git commit -s`).
- Before committing: run `git status` and read what you are about to add. Add files by name. Don't blindly `git add -A`.
- Before pushing: `just ci` passes, then `git pull --rebase origin main`, then `git push`. Afterwards check CI (`gh run list --limit 3`, `gh run watch`). If `main` goes red, fix forward promptly.
- Never force-push or rewrite history on `main`. Don't create tags or releases unless asked.
- **`.gitignore` is maintained from day one.** The rule: ignore anything that a documented command can regenerate (build output, caches, logs, VM images, bundles in `dist/`). Commit everything needed to reproduce a build: `Cargo.lock`, `rust-toolchain.toml`, the Gradle wrapper, scripts, CI workflows, templates (`*.example`), docs. Never commit secrets, signing keys, ISOs, VM disks or personal config. When you add a tool or generate a new kind of file, update `.gitignore` in the same commit. A fresh clone plus the documented setup must build and test.

## Keep tooling current

You own the `justfile`, `scripts/` and CI workflows. Whenever you hit a missing, wrong or repeated manual step (a build step, a test setup, a packaging step, a VM need), add or fix the recipe or script **in the same change**, and update the command table in `docs/DEVELOPMENT.md`. Rules:

- Recipes stay thin; logic lives in `scripts/` (bash for Linux, PowerShell in `scripts/windows/`). Invoke scripts through `bash`/`pwsh` so the executable bit doesn't matter.
- Idempotent, fail fast (`set -euo pipefail`), clear error messages, no hidden global state, no hardcoded personal paths.
- New recipes get a one-line `#` doc comment so `just` lists them.
- Scripts that need secrets or machine-specific values read them from gitignored files with an `*.example` template.
- Replace stubs (they are marked `STUB`/`TODO`) as soon as the real thing is needed.

## VMs

No VMs exist yet. VMs are only for checking that things **work** (driver loads, monitor appears, modes enumerate, install flow), never for measuring performance.

- Set them up **when first needed**, following the "VM setup runbook" in `docs/TESTING.md`. A Windows 11 guest is needed for the IddCx driver (`just vm-driver`); the KDE Plasma guest before the first Linux Tier 2 suite; the Android emulator when app tests start.
- Do the setup yourself, through scripts in `scripts/vm/` so it is reproducible. Images and state live outside the repo (`$LIBRETAB_VM_DIR`).
- **Ask the maintainer before every `sudo` command**, stating what it does and why. Don't batch-approve.
- The maintainer provides the Windows 11 ISO. Ask for its path (stored in the gitignored `scripts/vm/local.env`). Never download Windows images yourself.
- Never touch real disks or partitions, the dual-boot setup, or the host bootloader. VM disks are files under `$LIBRETAB_VM_DIR` only.
- Use `just vm-*` recipes for runs, not raw `virsh`/`qemu` commands, so every run starts clean and returns structured JSON. Raw commands are fine while building the harness itself.

## Bug ledger

`docs/BUGS.md` is the ledger of **bugs encountered during development and the fixes applied**. For every real defect in LibreTab's own code or harness (including ones found by tests, CI, spikes or review):

1. Add an entry when you find it (ID `B-NNN`, area, platform, how to reproduce, evidence).
2. When fixed, fill in root cause, fix commit, and the regression test. Add the commit hash in your next commit if you can't know it beforehand.
3. A fix without a regression test needs a stated reason.

Not for the ledger: open design risks (see "Known risks" in `docs/ROADMAP.md`), decisions (`docs/DECISIONS.md`), or environment problems that aren't product bugs (add a troubleshooting note to `docs/DEVELOPMENT.md`).

## How to work

1. Read only the docs relevant to the task: protocol work, `docs/PROTOCOL.md`; OS-specific work, `docs/PLATFORMS.md`; structure, `docs/ARCHITECTURE.md` and `docs/DECISIONS.md`.
2. For risky or unknown areas (evdi, IddCx, NVENC/VAAPI, MediaCodec low-latency, pen events) do a **time-boxed spike** first: throwaway code under `spikes/<name>/` with a README (question, method, result, recommendation). Record outcomes in `docs/DECISIONS.md` (decisions) and `docs/ROADMAP.md` (risk status). Don't build features on unverified assumptions.
3. Write tests with the change. Bug fixes get a regression test.
4. Keep docs current: if behavior, protocol, setup or layout changes, update the matching doc in the same commit.
5. Work autonomously on routine tasks. Don't stop to ask permission for edits, builds, tests, commits or pushes to `main`.

## Stop and ask first

These need a human decision:

- Changing the wire format or Noise handshake/pairing behavior (`docs/PROTOCOL.md`).
- Anything touching key storage, authentication or crypto primitives.
- Adding a dependency with a non-GPLv3-compatible or unclear license (`cargo deny` must pass).
- **Any `sudo` command**, loading/unloading kernel modules, changing udev rules, partitions, boot configuration, or `bcdedit` on the dev machine.
- Force-pushing, rewriting published history, deleting branches/tags/releases, or creating a tag/release.
- Downloading Windows images, or anything with licensing implications.
- Anything that adds telemetry, third-party network calls, or ads. The answer is always no.

## Code rules

**Rust**
- `cargo fmt` and `cargo clippy -- -D warnings` clean. No `unwrap()`/`expect()` in non-test code without a comment explaining why it cannot fail.
- `unsafe` only in small, dedicated modules. Every `unsafe` block has a `// SAFETY:` comment. Wrap FFI (evdi, libva, D3D11, NVENC) in safe types.
- Errors: `thiserror` in libraries, `anyhow` only in binaries. Logging with `tracing`.
- Never block the capture/encode/send hot path with allocation-heavy or locking code. Prefer bounded channels and drop-oldest for video.
- Latency over completeness: video is dropped, never queued unboundedly.

**Kotlin**
- ktlint and detekt clean. Coroutines for async; the receive-to-decode path runs on a dedicated thread. Render video via `SurfaceView`, not Compose. Protocol and crypto come from the shared Rust crate; never reimplement them.

**C++ (driver)**
- Keep the driver minimal: create monitors, publish EDID modes, hand frames to the host. Logic belongs in Rust.
- RAII, no exceptions across driver boundaries, run Microsoft static analysis. Test only inside a VM with test signing.

**General**
- No secrets, keys or device identifiers in logs. Pairing codes are never logged.
- Public items and protocol messages are documented.

## Definition of done

- `just ci` passes and the change is pushed to `main` with CI green.
- Tests cover the new behavior.
- Docs updated if behavior, protocol, setup or layout changed.
- Decisions recorded in `docs/DECISIONS.md`; bugs and fixes logged in `docs/BUGS.md`; new risks in `docs/ROADMAP.md`.
- `justfile`, `scripts/` and `.gitignore` updated if the change needed them.
- For anything in "Stop and ask first", the maintainer has signed off.
