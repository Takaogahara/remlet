#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

export PATH="$HOME/.cargo/bin:$PATH"

if ! pkg-config --exists webkit2gtk-4.1; then
  echo "Installing Linux desktop system dependencies (requires sudo)..."
  sudo apt-get update
  sudo apt-get install -y \
    libwebkit2gtk-4.1-dev \
    libgtk-3-dev \
    libayatana-appindicator3-dev \
    librsvg2-dev \
    libssl-dev \
    libdbus-1-dev \
    patchelf \
    build-essential
fi

echo "Running Rust core tests..."
cargo test -p deadlock-core

echo "Building release binary..."
cargo build --release

echo ""
echo "Built standalone executable: $(pwd)/target/release/remlet"
echo "Optional: install tauri-cli ('cargo install tauri-cli --version ^2') and run 'cargo tauri build' for .deb/.AppImage installers."
