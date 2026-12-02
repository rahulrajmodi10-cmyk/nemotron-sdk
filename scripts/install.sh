#!/usr/bin/env bash
# Install Nemotron SDK on current platform

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"

# Colors
RED='\033[0;31m'
GREEN='\033[0;32m'
YELLOW='\033[1;33m'
BLUE='\033[0;34m'
NC='\033[0m'

log_info() { echo -e "${GREEN}[INFO]${NC} $*"; }
log_warn() { echo -e "${YELLOW}[WARN]${NC} $*"; }
log_error() { echo -e "${RED}[ERROR]${NC} $*"; }
log_step() { echo -e "${BLUE}[STEP]${NC} $*"; }

# Detect platform
OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"

case "$OS" in
    linux)
        PLATFORM="linux"
        ;;
    darwin)
        PLATFORM="macos"
        ;;
    *)
        log_error "Unsupported OS: $OS"
        exit 1
        ;;
esac

case "$ARCH" in
    x86_64|amd64)
        ARCH="x86_64"
        ;;
    aarch64|arm64)
        ARCH="aarch64"
        ;;
    *)
        log_error "Unsupported architecture: $ARCH"
        exit 1
        ;;
esac

TARGET="${ARCH}-unknown-${PLATFORM}-gnu"
if [[ "$PLATFORM" == "macos" ]]; then
    TARGET="${ARCH}-apple-darwin"
fi

# For Android/Termux
if [[ -n "${TERMUX_VERSION:-}" ]] || [[ -n "${ANDROID_ROOT:-}" ]]; then
    PLATFORM="android"
    case "$ARCH" in
        aarch64) TARGET="aarch64-linux-android" ;;
        x86_64)  TARGET="x86_64-linux-android" ;;
        *)
            log_error "Unsupported Android architecture: $ARCH"
            exit 1
            ;;
    esac
fi

INSTALL_DIR="${HOME}/.local/bin"
CONFIG_DIR="${HOME}/.config/nemotron"
DATA_DIR="${HOME}/.local/share/nemotron"
RELEASE_BASE="${NEMOTRON_RELEASE_BASE:-https://github.com/rahulrajmodi10-cmyk/nemotron-sdk/releases}"

# Parse arguments
FORCE=false
CHANNEL="stable"
VERSION=""

while [[ $# -gt 0 ]]; do
    case $1 in
        --force)
            FORCE=true
            shift
            ;;
        --channel)
            CHANNEL="$2"
            shift 2
            ;;
        --version)
            VERSION="$2"
            shift 2
            ;;
        --install-dir)
            INSTALL_DIR="$2"
            shift 2
            ;;
        *)
            log_error "Unknown option: $1"
            exit 1
            ;;
    esac
done

log_step "Installing Nemotron SDK for $TARGET (channel: $CHANNEL)"

# Create directories
mkdir -p "$INSTALL_DIR" "$CONFIG_DIR" "$DATA_DIR"

# Download binary
BINARY_NAME="nemotron-${TARGET}"

if [[ -n "$VERSION" ]]; then
    DOWNLOAD_URL="${RELEASE_BASE}/download/v${VERSION}/${BINARY_NAME}"
else
    DOWNLOAD_URL="${RELEASE_BASE}/latest/download/${BINARY_NAME}"
fi

log_info "Downloading from $DOWNLOAD_URL"

TEMP_FILE=$(mktemp)
TEMP_SUM="${TEMP_FILE}.sha256"
trap 'rm -f "$TEMP_FILE" "$TEMP_SUM"' EXIT

if command -v curl >/dev/null 2>&1; then
    curl -fsSL -o "$TEMP_FILE" "$DOWNLOAD_URL" || {
        log_error "Failed to download binary"
        exit 1
    }
    curl -fsSL -o "$TEMP_SUM" "${DOWNLOAD_URL}.sha256" 2>/dev/null || true
elif command -v wget >/dev/null 2>&1; then
    wget -q -O "$TEMP_FILE" "$DOWNLOAD_URL" || {
        log_error "Failed to download binary"
        exit 1
    }
    wget -q -O "$TEMP_SUM" "${DOWNLOAD_URL}.sha256" 2>/dev/null || true
else
    log_error "curl or wget required"
    exit 1
fi

# Verify the published SHA-256 when a checksum file is available.
if [[ -s "$TEMP_SUM" ]]; then
    EXPECTED_HASH=$(cut -d' ' -f1 "$TEMP_SUM")
    ACTUAL_HASH=""
    if command -v sha256sum >/dev/null 2>&1; then
        ACTUAL_HASH=$(sha256sum "$TEMP_FILE" | cut -d' ' -f1)
    elif command -v shasum >/dev/null 2>&1; then
        ACTUAL_HASH=$(shasum -a 256 "$TEMP_FILE" | cut -d' ' -f1)
    fi

    if [[ -z "$ACTUAL_HASH" ]]; then
        log_warn "No SHA-256 tool found; skipping checksum verification"
    elif [[ "$ACTUAL_HASH" != "$EXPECTED_HASH" ]]; then
        log_error "Checksum mismatch for downloaded binary"
        exit 1
    else
        log_info "Checksum verified"
    fi
else
    log_warn "No published checksum found; skipping verification"
fi

# Make executable
chmod +x "$TEMP_FILE"

# Verify binary works
if ! "$TEMP_FILE" --version >/dev/null 2>&1; then
    log_error "Downloaded binary failed to run"
    exit 1
fi

# Install
INSTALL_PATH="${INSTALL_DIR}/nemotron"
if [[ -f "$INSTALL_PATH" && "$FORCE" != "true" ]]; then
    log_warn "Binary already exists at $INSTALL_PATH. Use --force to overwrite."
    exit 1
fi

mv "$TEMP_FILE" "$INSTALL_PATH"
log_info "Installed to $INSTALL_PATH"

# Create default config if not exists
CONFIG_FILE="${CONFIG_DIR}/config.toml"
if [[ ! -f "$CONFIG_FILE" ]]; then
    cat > "$CONFIG_FILE" <<EOF
# Nemotron SDK Configuration
[agent]
name = "nemotron-agent"

[memory]
path = "${DATA_DIR}/memory"
max_entries = 10000
ttl_days = 30

[planning]
max_steps = 50
max_retries = 3
timeout_secs = 300

# LLM API (optional - for cloud inference)
# [llm]
# endpoint = "https://api.nvidia.com/v1"
# api_key = "your-api-key"
# model = "nemotron-3-ultra"

# Update settings
[update]
server_url = "https://updates.nemotron.dev"
channel = "${CHANNEL}"
check_interval_hours = 6
auto_install = false
EOF
    log_info "Created default config at $CONFIG_FILE"
fi

# Add to PATH if needed
SHELL_RC=""
if [[ -n "${BASH_VERSION:-}" ]]; then
    SHELL_RC="${HOME}/.bashrc"
elif [[ -n "${ZSH_VERSION:-}" ]]; then
    SHELL_RC="${HOME}/.zshrc"
elif [[ -n "${FISH_VERSION:-}" ]]; then
    SHELL_RC="${HOME}/.config/fish/config.fish"
fi

if [[ -n "$SHELL_RC" && -f "$SHELL_RC" ]]; then
    if ! grep -q "$INSTALL_DIR" "$SHELL_RC"; then
        echo "export PATH=\"${INSTALL_DIR}:\$PATH\"" >> "$SHELL_RC"
        log_info "Added $INSTALL_DIR to PATH in $SHELL_RC"
    fi
fi

# Verify installation
log_info "Verifying installation..."
"$INSTALL_PATH" --version

log_info "Installation complete!"
log_info "Run 'nemotron --help' to get started"
log_info "Config file: $CONFIG_FILE"
log_info "Data directory: $DATA_DIR"