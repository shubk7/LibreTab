#!/usr/bin/env bash
# Build the Rust shared library for Android and generate the Kotlin bindings.
#
#   scripts/android/build-rust.sh [ABI ...]     (default: arm64-v8a)
#
# ABIs are cargo-ndk names: arm64-v8a, armeabi-v7a, x86, x86_64. Output:
#   android/app/src/main/jniLibs/<ABI>/liblibretab_android.so
#   android/app/src/main/java/uniffi/libretab_android/libretab_android.kt
#
# Needs cargo-ndk, the Android NDK and the Rust Android targets. Both outputs
# are generated, so they are gitignored.
set -euo pipefail

repo_root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
app_dir="$repo_root/android/app"
abis=("$@")
if [[ ${#abis[@]} -eq 0 ]]; then
    abis=(arm64-v8a)
fi

# Resolve the NDK from the environment instead of hardcoding a local path.
if [[ -z ${ANDROID_NDK_HOME:-} ]]; then
    if [[ -n ${ANDROID_NDK_ROOT:-} ]]; then
        ANDROID_NDK_HOME=$ANDROID_NDK_ROOT
    else
        sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-}}
        if [[ -n $sdk ]]; then
            newest=$(find "$sdk/ndk" -mindepth 1 -maxdepth 1 -type d 2>/dev/null | sort -V | tail -1)
            ANDROID_NDK_HOME=${newest:-}
        fi
    fi
fi
if [[ -z ${ANDROID_NDK_HOME:-} || ! -d $ANDROID_NDK_HOME ]]; then
    echo "error: no Android NDK found." >&2
    echo "       set ANDROID_NDK_HOME, or install one with:" >&2
    echo "       sdkmanager --install 'ndk;28.2.13676358'" >&2
    exit 1
fi
if ! cargo ndk --version >/dev/null 2>&1; then
    echo "error: cargo-ndk is not installed (cargo install cargo-ndk)" >&2
    exit 1
fi
export ANDROID_NDK_HOME

for abi in "${abis[@]}"; do
    case $abi in
        arm64-v8a) rust_target=aarch64-linux-android ;;
        armeabi-v7a) rust_target=armv7-linux-androideabi ;;
        x86) rust_target=i686-linux-android ;;
        x86_64) rust_target=x86_64-linux-android ;;
        *)
            echo "error: unknown ABI $abi" >&2
            exit 1
            ;;
    esac
    if ! rustup target list --installed | grep -qx "$rust_target"; then
        echo "==> installing Rust target $rust_target"
        rustup target add "$rust_target"
    fi

    echo "==> building liblibretab_android.so for $abi"
    cargo ndk --manifest-path "$repo_root/Cargo.toml" \
        -t "$abi" -o "$app_dir/src/main/jniLibs" \
        build -p libretab-android --release
done

# Bindings are generated from the host build of the same crate.
echo "==> generating Kotlin bindings"
cargo build --manifest-path "$repo_root/Cargo.toml" -p libretab-android
out_dir="$app_dir/src/main/java"
cargo run --manifest-path "$repo_root/Cargo.toml" \
    -p libretab-android --features bindgen --bin uniffi-bindgen -- \
    generate \
    --library "$repo_root/target/debug/liblibretab_android.so" \
    --language kotlin \
    --no-format \
    --out-dir "$out_dir"

echo "==> done: $app_dir/src/main/jniLibs and $out_dir/uniffi"
