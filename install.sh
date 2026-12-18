#!/usr/bin/env bash
set -euo pipefail

REPO="parameters-tools/box"
INSTALL_DIR="${BOX_INSTALL_DIR:-$HOME/.local/bin}"
BIN_PATH="$INSTALL_DIR/box"
ASSET_URL="https://github.com/$REPO/releases/latest/download/box-linux-x86_64.tar.gz"

mkdir -p "$INSTALL_DIR"

echo "Installing BOX (Container Deployment Agent)..."

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

installed=0

# 1. Try prebuilt GitHub Release binary on Linux x86_64 (with SHA-256 verification)
SUMS_URL="https://github.com/$REPO/releases/latest/download/SHA256SUMS"
if [ "$(uname -s)" = "Linux" ] && [ "$(uname -m)" = "x86_64" ] && command -v curl >/dev/null 2>&1; then
  if curl -fsSL "$ASSET_URL" -o "$TMP_DIR/box-linux-x86_64.tar.gz" 2>/dev/null \
    && curl -fsSL "$SUMS_URL" -o "$TMP_DIR/SHA256SUMS" 2>/dev/null; then
    if command -v sha256sum >/dev/null 2>&1 && (cd "$TMP_DIR" && sha256sum -c SHA256SUMS >/dev/null 2>&1); then
      tar -xzf "$TMP_DIR/box-linux-x86_64.tar.gz" -C "$TMP_DIR" box
      if [ -f "$TMP_DIR/box" ]; then
        install -m 755 "$TMP_DIR/box" "$BIN_PATH"
        installed=1
        echo "Verified and installed prebuilt binary to $BIN_PATH"
      fi
    else
      echo "Warning: SHA-256 checksum verification failed or sha256sum missing; falling back to source build." >&2
    fi
  fi
fi

# 2. Fallback: build from local repo or clone from GitHub
if [ "$installed" -eq 0 ]; then
  if ! command -v cargo >/dev/null 2>&1; then
    echo "Error: No prebuilt binary available and 'cargo' is not installed." >&2
    echo "Install Rust from https://rustup.rs and re-run this script." >&2
    exit 1
  fi

  if [ -f "./Cargo.toml" ] && grep -q 'name = "box"' "./Cargo.toml"; then
    echo "Building from local repository..."
    cargo build --release
    install -m 755 "./target/release/box" "$BIN_PATH"
  else
    echo "Cloning https://github.com/$REPO.git..."
    git clone --depth 1 "https://github.com/$REPO.git" "$TMP_DIR/src"
    (cd "$TMP_DIR/src" && cargo build --release)
    install -m 755 "$TMP_DIR/src/target/release/box" "$BIN_PATH"
  fi
  echo "Built and installed binary to $BIN_PATH"
fi

if ! command -v docker >/dev/null 2>&1; then
  echo "Note: 'docker' was not found in PATH. Install Docker before running container builds."
fi

case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    echo ""
    echo "Add $INSTALL_DIR to your PATH (e.g. in ~/.bashrc):"
    echo "  export PATH=\"$INSTALL_DIR:\$PATH\""
    ;;
esac

echo ""
echo "Done! Run 'box' in any project directory and type '/setup' to configure your LLM API key."
