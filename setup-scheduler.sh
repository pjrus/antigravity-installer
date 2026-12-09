#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RUST_CRATE_DIR="$SCRIPT_DIR/antigravity-updater-gui"
BIN_DIR="$HOME/.local/bin"
UPDATER_PATH="$BIN_DIR/antigravity-update"
GUI_PATH="$BIN_DIR/antigravity-update-gui"
AUTOSTART_DIR="$HOME/.config/autostart"
AUTOSTART_FILE="$AUTOSTART_DIR/antigravity-updater-tray.desktop"
STATE_FILE="$HOME/.local/state/antigravity-updater/last-auto-check"

SYSTEMD_USER_DIR="$HOME/.config/systemd/user"
LEGACY_TIMER="antigravity-update.timer"
LEGACY_SERVICE="antigravity-update.service"
LEGACY_RUNNER="$BIN_DIR/antigravity-scheduled-update"

ACTION="enable"

usage() {
  cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Manages the Antigravity Updater tray daemon (with built-in 12:00 AM
auto-update and native Linux notifications) and cleans up any legacy
systemd user timer.

Options:
  --enable    Install autostart, remove legacy systemd timer, and start tray (default)
  --disable   Stop tray daemon, remove autostart, and remove legacy systemd timer
  --status    Show tray daemon, autostart, last auto-check, and legacy timer status
  -h, --help  Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --enable)
      ACTION="enable"
      shift
      ;;
    --disable)
      ACTION="disable"
      shift
      ;;
    --status)
      ACTION="status"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

cleanup_legacy_systemd() {
  local removed=0
  if command -v systemctl >/dev/null 2>&1; then
    if systemctl --user is-enabled "$LEGACY_TIMER" >/dev/null 2>&1 || \
       systemctl --user is-active "$LEGACY_TIMER" >/dev/null 2>&1; then
      systemctl --user disable --now "$LEGACY_TIMER" >/dev/null 2>&1 || true
      removed=1
    fi
  fi

  for f in "$SYSTEMD_USER_DIR/$LEGACY_TIMER" "$SYSTEMD_USER_DIR/$LEGACY_SERVICE" "$LEGACY_RUNNER"; do
    if [[ -e "$f" ]]; then
      rm -f "$f"
      removed=1
    fi
  done

  if [[ "$removed" -eq 1 ]] && command -v systemctl >/dev/null 2>&1; then
    systemctl --user daemon-reload >/dev/null 2>&1 || true
    echo "Removed legacy systemd timer/service ($LEGACY_TIMER)."
  fi
}

case "$ACTION" in
  status)
    echo "Tray binary:   $([[ -x "$GUI_PATH" ]] && echo "installed ($GUI_PATH)" || echo "missing")"
    if pgrep -af "$GUI_PATH --tray" >/dev/null 2>&1; then
      echo "Tray process:  running"
    else
      echo "Tray process:  stopped"
    fi
    echo "Autostart:     $([[ -f "$AUTOSTART_FILE" ]] && echo "enabled ($AUTOSTART_FILE)" || echo "disabled")"
    if [[ -f "$STATE_FILE" ]]; then
      echo "Last 12 AM run: $(cat "$STATE_FILE")"
    else
      echo "Last 12 AM run: none recorded yet"
    fi
    if [[ -e "$SYSTEMD_USER_DIR/$LEGACY_TIMER" ]]; then
      echo "Legacy timer:  present ($SYSTEMD_USER_DIR/$LEGACY_TIMER)"
    else
      echo "Legacy timer:  none"
    fi
    exit 0
    ;;
  disable)
    pkill -f "$GUI_PATH --tray" 2>/dev/null || true
    rm -f "$AUTOSTART_FILE"
    cleanup_legacy_systemd
    echo "Stopped tray daemon and removed autostart."
    exit 0
    ;;
esac

# Ensure antigravity-update is installed
if [[ ! -x "$UPDATER_PATH" ]]; then
  if [[ -f "$SCRIPT_DIR/install-antigravity.sh" ]]; then
    mkdir -p "$BIN_DIR"
    cp "$SCRIPT_DIR/install-antigravity.sh" "$UPDATER_PATH"
    chmod +x "$UPDATER_PATH"
    echo "Installed updater command to $UPDATER_PATH"
  else
    echo "Error: $UPDATER_PATH not found. Run install-antigravity.sh first." >&2
    exit 1
  fi
fi

# Ensure Rust GUI + tray binary is installed
if [[ ! -x "$GUI_PATH" ]]; then
  if [[ -f "$RUST_CRATE_DIR/Cargo.toml" ]] && command -v cargo >/dev/null 2>&1; then
    echo "Building Rust GUI + tray binary..."
    cargo build --release --manifest-path "$RUST_CRATE_DIR/Cargo.toml"
    mkdir -p "$BIN_DIR"
    cp "$RUST_CRATE_DIR/target/release/antigravity-updater-gui" "$GUI_PATH"
    chmod +x "$GUI_PATH"
  else
    echo "Error: $GUI_PATH not found. Run patch-gui-updater.sh first." >&2
    exit 1
  fi
fi

cleanup_legacy_systemd

mkdir -p "$AUTOSTART_DIR"
cat > "$AUTOSTART_FILE" <<EOF
[Desktop Entry]
Name=Antigravity Updater Tray
Comment=Background system tray and 12:00 AM auto-updater for Antigravity
Exec=$GUI_PATH --tray
Icon=system-software-update
Terminal=false
Type=Application
Categories=Utility;
X-GNOME-Autostart-enabled=true
EOF
echo "Installed tray autostart: $AUTOSTART_FILE"

pkill -f "$GUI_PATH --tray" 2>/dev/null || true
nohup "$GUI_PATH" --tray >/dev/null 2>&1 &
echo "Started background tray icon ($GUI_PATH --tray)"
echo ""
echo "Check status anytime with:"
echo "  $(basename "$0") --status"
