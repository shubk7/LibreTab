# LibreTab task runner (https://github.com/casey/just). Run `just` to list recipes.
#
# This file is maintained by whoever (human or agent) hits a missing or changed step:
# add or update recipes and scripts in the same commit as the change that needs them,
# and keep the table in docs/DEVELOPMENT.md in sync. Keep recipes thin; put logic in scripts/.
# Scripts are invoked through `bash`/`pwsh` so they work even without the executable bit.

set shell := ["bash", "-euo", "pipefail", "-c"]

# Show all recipes
default:
    @just --list --unsorted

# --- setup -----------------------------------------------------------------------

# Check that required/recommended tools are installed (prints install hints)
check-tools:
    @bash scripts/check-tools.sh

# --- build, test, lint -------------------------------------------------------------

# Build the whole Rust workspace
build:
    cargo build --workspace

# Run the host daemon (add --display evdi for a real output)
daemon *args:
    cargo run -p libretab-daemon -- {{ args }}

# Run the CLI client against a running daemon
cli *args:
    cargo run -p libretab-cli -- {{ args }}

# Run the Slint dashboard against a running daemon
gui *args:
    cargo run -p libretab-gui -- {{ args }}

# Format all Rust code
fmt:
    cargo fmt --all

# Formatting check, clippy (warnings are errors), license/advisory checks
lint:
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --all-features -- -D warnings
    cargo deny check
    # Shell scripts are linted when shellcheck is installed; CI and dev
    # machines without it still pass.
    @if command -v shellcheck >/dev/null 2>&1; then shellcheck scripts/; fi
    # Documented `just` invocations must work as written (B-061).
    @bash scripts/check-docs.sh
    # Kotlin lint runs in `just android-test` (it needs the Android SDK/NDK).

# Type-check Windows-only host code (no Windows linker needed)
check-windows:
    rustup target add x86_64-pc-windows-msvc
    cargo check -p libretab-display --lib --example swdevice --example display_client --target x86_64-pc-windows-msvc
    cargo check -p libretab-display-host --target x86_64-pc-windows-msvc
    cargo check -p libretab-core -p libretab-daemon -p libretab-cli --target x86_64-pc-windows-msvc --no-default-features
    cargo check -p libretab-gui --target x86_64-pc-windows-msvc

# Unit and integration tests
test:
    cargo nextest run --workspace

# Encoder tests with the FFmpeg backend (needs FFmpeg development headers)
test-encode:
    cargo nextest run -p libretab-encode --features ffmpeg

# Integration tests against the simulated tablet (libretab-simclient)
sim:
    cargo nextest run -p libretab-simclient --features simclient-tests

# Tier 2: evdi output + capture on the real desktop (needs the module loaded)
evdi-test:
    cargo test -p libretab-display --test evdi_module -- --ignored --nocapture

# Create the uinput pen/touch devices and check them against the real compositor.
# Add --gesture to inject a stroke and a two-finger tap (it moves the pointer).
input-probe *args:
    cargo run --release -p libretab-input --features uinput --example uinput_probe -- {{ args }}

# Measure the compositor's commit cadence on an evdi output (module + libevdi loaded)
evdi-rate *args:
    cargo run --release -p libretab-display --example evdi_rate -- {{ args }}

# Build the required pageflip-at-commit evdi module + libevdi (see packaging/evdi/README.md)
evdi-patch *args:
    @bash scripts/evdi/build-patched.sh {{ args }}

# Build unmodified stock evdi + libevdi, the baseline for capture-rate comparisons
evdi-stock *args:
    @bash scripts/evdi/build-patched.sh --stock {{ args }}

# Build a KWin with the evdi GPU-rendering fix (not part of CI; see packaging/kwin/README.md)
kwin-patch *args:
    @bash scripts/kwin/build-patched.sh {{ args }}

# Build the Rust shared library and generate the Kotlin bindings (default arm64-v8a)
android-rust *abis:
    bash scripts/android/build-rust.sh {{ abis }}

# Build the Android debug APK (builds the Rust library and bindings first)
android: android-rust
    cd android && ./gradlew :app:assembleDebug

# Kotlin lint and JVM unit tests (needs the Android SDK and NDK)
android-test: android-rust
    cd android && ./gradlew :app:ktlintCheck :app:detekt :app:testDebugUnitTest

# Parser fuzz targets (needs nightly and cargo-fuzz). Example: just fuzz framing.
# The gnu target avoids cargo-fuzz's musl default, whose static libc conflicts
# with AddressSanitizer (the same reason CI pins it).
fuzz target="framing" *args:
    cargo +nightly fuzz run --target x86_64-unknown-linux-gnu {{ target }} {{ args }}

# Short fuzz smoke run used by `just ci`
fuzz-smoke:
    cargo +nightly fuzz run --target x86_64-unknown-linux-gnu framing -- -max_total_time=10
    cargo +nightly fuzz run --target x86_64-unknown-linux-gnu messages -- -max_total_time=10

# Everything CI runs. Run this before pushing.
ci: lint check-windows test test-encode sim android-test fuzz-smoke dist
    # The C++ driver and the Windows bundle are built by CI's `windows` job
    # (needs the WDK); locally use `just vm-driver win11 dist`.

# Real-hardware benchmarks (see docs/TESTING.md, tier 3)
bench:
    @echo "TODO: real-hardware benchmarks. Not implemented yet."

# --- packaging (see docs/PLATFORMS.md, "Packaging") ----------------------------------

# Build the Linux release bundle into dist/ (Windows: `just dist-windows` on Windows)
dist:
    @bash scripts/dist.sh

# Build the Windows release bundle into dist/ (run on Windows with the WDK toolchain)
dist-windows:
    @powershell -NoProfile -ExecutionPolicy Bypass -File scripts/windows/dist.ps1

# --- VM harness (see docs/TESTING.md, tier 2 and the VM setup runbook) -----------------
# Contract: clean state every run, ONE JSON object on stdout, logs in $LIBRETAB_VM_DIR.

# Install a VM base image (slow; Windows needs the ISO in scripts/vm/local.env)
vm-setup vm *args:
    @bash scripts/vm/setup.sh {{ vm }} {{ args }}

# List VMs and their base images
vm-list:
    @bash scripts/vm/list.sh

# Run a suite in a clean VM and print one JSON result. Example: just vm-test win11 smoke
vm-test vm suite:
    @bash scripts/vm/test.sh {{ vm }} {{ suite }}

# Stop a VM and discard its state (--dev also deletes the dev disk)
vm-reset vm *args:
    @bash scripts/vm/reset.sh {{ vm }} {{ args }}

# Run one command in a VM and print its output
vm-shell vm *cmd:
    @bash scripts/vm/shell.sh {{ vm }} {{ cmd }}

# Boot or reuse a persistent dev VM (installs persist across calls)
vm-dev vm *cmd:
    @bash scripts/vm/dev.sh {{ vm }} {{ cmd }}

# Install the driver toolchain (VS Build Tools + SDK + WDK) in the dev VM
vm-toolchain vm:
    @bash scripts/vm/toolchain.sh {{ vm }}

# Build, install and test the Windows display driver in the dev VM
vm-driver vm stage="build":
    @bash scripts/vm/driver.sh {{ vm }} {{ stage }}

# Freeze a kept setup VM (LIBRETAB_VM_KEEP=1) after fixing provisioning by hand
vm-freeze vm:
    @bash scripts/vm/freeze.sh {{ vm }}
