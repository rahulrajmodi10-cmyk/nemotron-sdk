#!/usr/bin/env bash
# Release script for Nemotron SDK

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT_DIR="$(dirname "$SCRIPT_DIR")"
cd "$ROOT_DIR"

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

# Get version from Cargo.toml
VERSION=$(grep '^version' Cargo.toml | head -1 | sed 's/.*"\(.*\)".*/\1/')
TAG="v${VERSION}"

log_step "Preparing release ${TAG}"

# Check if tag already exists
if git rev-parse "${TAG}" >/dev/null 2>&1; then
    log_error "Tag ${TAG} already exists"
    exit 1
fi

# Check for uncommitted changes
if [[ -n $(git status --porcelain) ]]; then
    log_warn "Uncommitted changes detected"
    git status --short
    read -p "Continue anyway? (y/N) " -n 1 -r
    echo
    if [[ ! $REPLY =~ ^[Yy]$ ]]; then
        exit 1
    fi
fi

# Run tests
log_step "Running tests..."
cargo test --workspace --all-targets

# Build all targets
log_step "Building release binaries..."
./scripts/build-all.sh --release

# Create release directory
RELEASE_DIR="$ROOT_DIR/release"
mkdir -p "$RELEASE_DIR"

# Generate checksums
log_step "Generating checksums..."
cd "$RELEASE_DIR"
for file in nemotron-*; do
    if [[ -f "$file" && ! "$file" =~ \.sha256$ ]]; then
        sha256sum "$file" > "${file}.sha256"
        log_info "Checksum for $file: $(cut -d' ' -f1 "${file}.sha256")"
    fi
done

# Create manifest
log_step "Creating release manifest..."
cat > "manifest.json" <<EOF
{
  "version": "${VERSION}",
  "tag": "${TAG}",
  "date": "$(date -u +%Y-%m-%dT%H:%M:%SZ)",
  "binaries": [
EOF

first=true
for file in nemotron-*; do
    if [[ -f "$file" && ! "$file" =~ \.sha256$ ]]; then
        if [[ "$first" == "true" ]]; then
            first=false
        else
            echo "    ," >> manifest.json
        fi
        sha256=$(cut -d' ' -f1 "${file}.sha256")
        size=$(stat -c%s "$file" 2>/dev/null || stat -f%z "$file" 2>/dev/null)
        # Extract target from filename (server binaries included).
        target="${file#nemotron-}"
        target="${target#server-}"
        target="${target%.exe}"
        cat >> manifest.json <<EOF
    {
      "name": "$file",
      "target": "$target",
      "sha256": "$sha256",
      "size": $size
    }
EOF
    fi
done

cat >> manifest.json <<EOF
  ]
}
EOF

log_info "Manifest created"

# Create git tag
log_step "Creating git tag ${TAG}..."
git tag -a "${TAG}" -m "Release ${TAG}"

# Push tag
log_step "Pushing tag..."
git push origin "${TAG}"

log_info "Release ${TAG} prepared!"
log_info "Release artifacts in: ${RELEASE_DIR}"
log_info ""
log_info "Next steps:"
log_info "  1. Create GitHub release at: https://github.com/rahulrajmodi10-cmyk/nemotron-sdk/releases/new?tag=${TAG}"
log_info "  2. Upload all files from ${RELEASE_DIR}"
log_info "  3. Update server with new release metadata"