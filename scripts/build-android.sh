#!/usr/bin/env bash
# Build the nemotron-android JNI shared library for Android ABIs.
#
# Usage:
#   ./scripts/build-android.sh                 # arm64-v8a
#   ./scripts/build-android.sh x86_64          # emulator
#   ./scripts/build-android.sh arm64-v8a x86_64
#
# Requires: cargo-ndk (cargo install cargo-ndk --locked) and the matching Rust
# target installed with rustup.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"
OUT_DIR="$ROOT_DIR/mobile/android/app/src/main/jniLibs"

if [[ $# -eq 0 ]]; then
    ABIS=("arm64-v8a")
else
    ABIS=("$@")
fi

if ! command -v cargo-ndk >/dev/null 2>&1; then
    echo "error: cargo-ndk not found" >&2
    echo "install it with: cargo install cargo-ndk --locked" >&2
    exit 1
fi

TARGETS=()
for abi in "${ABIS[@]}"; do
    case "$abi" in
        arm64-v8a|armeabi-v7a|x86|x86_64) ;;
        *)
            echo "error: unsupported ABI '$abi' (expected arm64-v8a, armeabi-v7a, x86 or x86_64)" >&2
            exit 1
            ;;
    esac
    TARGETS+=("-t" "$abi")
done

mkdir -p "$OUT_DIR"
cd "$ROOT_DIR"

echo "Building nemotron-android for: ${ABIS[*]}"
cargo ndk "${TARGETS[@]}" -o "$OUT_DIR" build -p nemotron-android --release

echo
echo "JNI libraries written to $OUT_DIR:"
find "$OUT_DIR" -name 'libnemotron_android.so' -print
