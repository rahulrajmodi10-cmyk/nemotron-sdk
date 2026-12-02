#!/usr/bin/env bash
# Build all targets for Nemotron SDK

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"
cd "$ROOT_DIR"

# Colors
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
NC='\033[0m'

log_info() { echo -e "${GREEN}[INFO]${NC} $*"; }
log_warn() { echo -e "${YELLOW}[WARN]${NC} $*"; }
log_error() { echo -e "${RED}[ERROR]${NC} $*"; }

# Default to the host target plus Android. Apple/Windows targets require the
# matching host OS or a cross toolchain; pass --target to build them explicitly.
HOST_TARGET="$(rustc -vV | sed -n 's/^host: //p')"
TARGETS=("$HOST_TARGET")
if [[ "$HOST_TARGET" != "aarch64-linux-android" ]]; then
    TARGETS+=("aarch64-linux-android")
fi

# Parse arguments
RELEASE=false
FEATURES=""
CUSTOM_TARGETS=()

while [[ $# -gt 0 ]]; do
    case $1 in
        --release)
            RELEASE=true
            shift
            ;;
        --target)
            CUSTOM_TARGETS+=("$2")
            shift 2
            ;;
        --features)
            FEATURES="$2"
            shift 2
            ;;
        *)
            log_error "Unknown option: $1"
            exit 1
            ;;
    esac
done

if [[ ${#CUSTOM_TARGETS[@]} -gt 0 ]]; then
    TARGETS=("${CUSTOM_TARGETS[@]}")
fi

# Install targets
log_info "Installing Rust targets..."
for target in "${TARGETS[@]}"; do
    rustup target add "$target" 2>/dev/null || true
done

# Locate the NDK toolchain for the current host, if we need it.
NDK_HOST_TAG=""
case "$(uname -s)" in
    Darwin) NDK_HOST_TAG="darwin-x86_64" ;;
    Linux)  NDK_HOST_TAG="linux-x86_64" ;;
esac

for target in "${TARGETS[@]}"; do
    case "$target" in
        *android*)
            # Building for the Android host (e.g. Termux) needs no NDK.
            if [[ "$target" == "$HOST_TARGET" ]]; then
                continue
            fi
            if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
                log_error "ANDROID_NDK_HOME must be set to cross-build $target"
                exit 1
            fi
            if [[ -z "$NDK_HOST_TAG" || ! -d "$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$NDK_HOST_TAG" ]]; then
                log_error "Unsupported Android NDK host toolchain at $ANDROID_NDK_HOME"
                exit 1
            fi
            ;;
    esac
done

# Build each target
BUILD_ARGS=()
if [[ "$RELEASE" == "true" ]]; then
    BUILD_ARGS+=("--release")
fi

if [[ -n "$FEATURES" ]]; then
    BUILD_ARGS+=("--features" "$FEATURES")
fi

for target in "${TARGETS[@]}"; do
    log_info "Building for $target..."

    # Set linker when cross-compiling for Android.
    if [[ "$target" == *"android"* && "$target" != "$HOST_TARGET" ]]; then
        NDK_BIN="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/$NDK_HOST_TAG/bin"
        export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$NDK_BIN/aarch64-linux-android21-clang"
        export CARGO_TARGET_ARMV7_LINUX_ANDROID_LINKER="$NDK_BIN/armv7a-linux-androideabi21-clang"
        export CARGO_TARGET_I686_LINUX_ANDROID_LINKER="$NDK_BIN/i686-linux-android21-clang"
        export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$NDK_BIN/x86_64-linux-android21-clang"
    fi

    if cargo build --target "$target" "${BUILD_ARGS[@]}" --workspace; then
        log_info "✓ Built $target"
    else
        log_error "✗ Failed to build $target"
        exit 1
    fi
done

log_info "All targets built successfully!"

# Copy binaries to release directory
RELEASE_DIR="$ROOT_DIR/release"
mkdir -p "$RELEASE_DIR"

for target in "${TARGETS[@]}"; do
    BIN_DIR="$ROOT_DIR/target/$target"
    if [[ "$RELEASE" == "true" ]]; then
        BIN_DIR="$BIN_DIR/release"
    fi

    BIN_PATH="$BIN_DIR/nemotron"
    if [[ -f "$BIN_PATH" ]]; then
        DEST="$RELEASE_DIR/nemotron-$target"
        cp "$BIN_PATH" "$DEST"
        log_info "Copied to $DEST"
    fi

    BIN_PATH="$BIN_DIR/nemotron-server"
    if [[ -f "$BIN_PATH" ]]; then
        DEST="$RELEASE_DIR/nemotron-server-$target"
        cp "$BIN_PATH" "$DEST"
        log_info "Copied server to $DEST"
    fi
done

log_info "Build complete! Binaries in $RELEASE_DIR"