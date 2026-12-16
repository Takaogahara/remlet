#!/usr/bin/env bash
set -euo pipefail
REPO_DIR="$(cd "$(dirname "$0")/.." && pwd)"
BIN_PATH="$REPO_DIR/target/release/remlet"
ICON_PATH="$REPO_DIR/icons/icon-dark.png"

if [[ ! -x "$BIN_PATH" ]]; then
  echo "Executable not found at $BIN_PATH. Building it first..."
  "$REPO_DIR/scripts/build.sh"
fi

APPS_DIR="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$APPS_DIR"

# Remove legacy desktop entry from prior name if present
rm -f "$APPS_DIR/deadlock-tracker.desktop"

cat > "$APPS_DIR/remlet.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Remlet
Comment=Deadlock companion tracker — live match scouting, play-session telemetry, and rank benchmarks
Exec=$BIN_PATH
Icon=$ICON_PATH
Terminal=false
Categories=Game;Utility;
StartupNotify=false
StartupWMClass=remlet
EOF

chmod +x "$APPS_DIR/remlet.desktop"
if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APPS_DIR" 2>/dev/null || true
fi
echo "Installed Ubuntu application launcher at: $APPS_DIR/remlet.desktop"
echo "You can now search 'Remlet' in your Ubuntu Apps menu or pin it to your dock."
