#!/usr/bin/env bash
set -euo pipefail

REPO_URL="https://github.com/pjrus/antigravity-installer.git"
BIN_DIR="$HOME/.local/bin"
TARGET_BIN="$BIN_DIR/antigravity-manager"
UPDATE_LINK="$BIN_DIR/antigravity-update"

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Error: '$1' is required to build from source." >&2
    echo "Install Rust/Cargo and gcc for your distro (see README.md), then re-run." >&2
    exit 1
  fi
}

require_cmd cargo
require_cmd gcc

SCRIPT_DIR=""
if [[ -n "${BASH_SOURCE[0]:-}" && -f "${BASH_SOURCE[0]}" ]]; then
  SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

TMP_DIR=""
cleanup() {
  [[ -n "$TMP_DIR" ]] && rm -rf "$TMP_DIR"
}
trap cleanup EXIT

if [[ -n "$SCRIPT_DIR" && -f "$SCRIPT_DIR/Cargo.toml" ]]; then
  BUILD_DIR="$SCRIPT_DIR"
  echo "Building from local repository: $BUILD_DIR"
else
  require_cmd git
  TMP_DIR="$(mktemp -d)"
  BUILD_DIR="$TMP_DIR/antigravity-installer"
  echo "Cloning $REPO_URL..."
  git clone --depth 1 "$REPO_URL" "$BUILD_DIR"
fi

echo "Compiling antigravity-manager (release)..."
cargo build --release --manifest-path "$BUILD_DIR/Cargo.toml"

mkdir -p "$BIN_DIR"
install -m 755 "$BUILD_DIR/target/release/antigravity-manager" "$TARGET_BIN"
ln -sfn "$TARGET_BIN" "$UPDATE_LINK"

echo "Installed: $TARGET_BIN"
echo "Symlink:   $UPDATE_LINK -> $TARGET_BIN"

"$TARGET_BIN" --enable-tray || true

if [[ ":$PATH:" != *":$BIN_DIR:"* ]]; then
  echo ""
  echo "Note: $BIN_DIR is not in your PATH. Add it with:"
  echo "  echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.bashrc && source ~/.bashrc"
fi

echo ""
echo "Done! Launch the GUI with:"
echo "  antigravity-manager"
echo "Or start the background tray icon now with:"
echo "  antigravity-manager --tray &"
