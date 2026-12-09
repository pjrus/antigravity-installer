#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
UPDATER_PATH="$BIN_DIR/antigravity-update"
RUNNER_PATH="$BIN_DIR/antigravity-scheduled-update"
DESKTOP_FILE="$APP_DIR/antigravity.desktop"
SYSTEMD_USER_DIR="$HOME/.config/systemd/user"
SERVICE_NAME="antigravity-update.service"
TIMER_NAME="antigravity-update.timer"
SERVICE_FILE="$SYSTEMD_USER_DIR/$SERVICE_NAME"
TIMER_FILE="$SYSTEMD_USER_DIR/$TIMER_NAME"
INSTALL_DIR="${ANTIGRAVITY_DIR:-$HOME/Antigravity}"

ACTION="enable"

usage() {
  cat <<EOF
Usage: $(basename "$0") [OPTIONS]

Sets up a systemd user timer on Linux (Fedora) to automatically run
antigravity-update every day at 12:00 AM (midnight), sends a desktop
notification when the screen is active, and adds a right-click
"Update Antigravity" action to the desktop launcher.

Options:
  --enable    Install and enable the 12:00 AM auto-update timer (default)
  --disable   Stop, disable, and remove the auto-update timer and service
  --status    Show current timer status and recent update logs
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

if ! command -v systemctl >/dev/null 2>&1; then
  echo "Error: systemctl not found. This scheduler requires systemd." >&2
  exit 1
fi

case "$ACTION" in
  status)
    systemctl --user status "$TIMER_NAME" "$SERVICE_NAME" --no-pager || true
    echo ""
    echo "Recent logs:"
    journalctl --user -u "$SERVICE_NAME" -n 20 --no-pager || true
    exit 0
    ;;
  disable)
    systemctl --user disable --now "$TIMER_NAME" 2>/dev/null || true
    rm -f "$TIMER_FILE" "$SERVICE_FILE" "$RUNNER_PATH"
    systemctl --user daemon-reload
    echo "Removed $TIMER_NAME, $SERVICE_NAME, and $RUNNER_PATH."
    exit 0
    ;;
esac

# Ensure antigravity-update is installed in ~/.local/bin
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

# Add right-click "Update Antigravity" action to existing desktop entry if present
if [[ -f "$DESKTOP_FILE" ]]; then
  if ! grep -q '^\[Desktop Action Update\]' "$DESKTOP_FILE"; then
    if grep -q '^Actions=' "$DESKTOP_FILE"; then
      sed -i 's/^Actions=\(.*\)$/Actions=\1Update;/' "$DESKTOP_FILE"
    else
      printf 'Actions=Update;\n' >> "$DESKTOP_FILE"
    fi
    cat >> "$DESKTOP_FILE" <<EOF

[Desktop Action Update]
Name=Update Antigravity
Exec=bash -c '"$UPDATER_PATH" && command -v notify-send >/dev/null 2>&1 && notify-send "Antigravity" "Antigravity is up to date." || (command -v notify-send >/dev/null 2>&1 && notify-send -u critical "Antigravity Update Failed" "Run antigravity-update in a terminal for details.")'
EOF
    if command -v update-desktop-database >/dev/null 2>&1; then
      update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
    fi
    echo "Added right-click 'Update Antigravity' action to $DESKTOP_FILE"
  fi
fi

mkdir -p "$BIN_DIR" "$SYSTEMD_USER_DIR"

# Create wrapper script for scheduled runs with screen-active desktop notifications
cat > "$RUNNER_PATH" <<EOF
#!/usr/bin/env bash
set -euo pipefail

INSTALL_DIR="\${ANTIGRAVITY_DIR:-$INSTALL_DIR}"
UPDATER_PATH="$UPDATER_PATH"

is_screen_active() {
  command -v notify-send >/dev/null 2>&1 || return 1

  # Check systemd-logind graphical session state if available
  if command -v loginctl >/dev/null 2>&1; then
    local sid active locked
    for sid in \$(loginctl list-sessions --no-legend 2>/dev/null | awk -v u="\$USER" '\$3 == u {print \$1}'); do
      active="\$(loginctl show-session "\$sid" -p Active --value 2>/dev/null || true)"
      locked="\$(loginctl show-session "\$sid" -p LockedHint --value 2>/dev/null || true)"
      if [[ "\$active" == "yes" && "\$locked" != "yes" ]]; then
        return 0
      fi
    done
  fi

  # Fallback: check freedesktop ScreenSaver D-Bus interface (KDE/GNOME)
  if command -v gdbus >/dev/null 2>&1; then
    local ss
    ss="\$(gdbus call --session --dest org.freedesktop.ScreenSaver --object-path /ScreenSaver --method org.freedesktop.ScreenSaver.GetActive 2>/dev/null || true)"
    if [[ "\$ss" == *"(false,)"* ]]; then
      return 0
    fi
  fi

  return 1
}

notify_if_active() {
  local urgency="\$1"
  local title="\$2"
  local body="\$3"
  if is_screen_active; then
    notify-send -u "\$urgency" -a "Antigravity" "\$title" "\$body" || true
  fi
}

if pgrep -f "\$INSTALL_DIR/" >/dev/null 2>&1; then
  echo "Antigravity is running; skipping scheduled update."
  notify_if_active "normal" "Antigravity Update Skipped" "Close Antigravity to apply the scheduled update, or right-click its icon → Update Antigravity."
  exit 0
fi

if output="\$("\$UPDATER_PATH" 2>&1)"; then
  printf '%s\n' "\$output"
  if [[ "\$output" != *"already up to date"* ]]; then
    notify_if_active "normal" "Antigravity Updated" "Antigravity has been updated to the latest version."
  fi
else
  status=\$?
  printf '%s\n' "\$output" >&2
  notify_if_active "critical" "Antigravity Update Failed" "Check logs with: journalctl --user -u antigravity-update.service"
  exit "\$status"
fi
EOF
chmod +x "$RUNNER_PATH"

cat > "$SERVICE_FILE" <<EOF
[Unit]
Description=Update Google Antigravity in ~/Antigravity
After=network-online.target
Wants=network-online.target

[Service]
Type=oneshot
ExecStart=$RUNNER_PATH
EOF

cat > "$TIMER_FILE" <<EOF
[Unit]
Description=Daily 12:00 AM Google Antigravity auto-update

[Timer]
OnCalendar=*-*-* 00:00:00
Persistent=true
RandomizedDelaySec=120

[Install]
WantedBy=timers.target
EOF

systemctl --user daemon-reload
systemctl --user enable --now "$TIMER_NAME"

echo ""
echo "Scheduled daily auto-update at 12:00 AM:"
echo "  Runner:  $RUNNER_PATH"
echo "  Service: $SERVICE_FILE"
echo "  Timer:   $TIMER_FILE"
echo ""
echo "Check status anytime with:"
echo "  $(basename "$0") --status"
echo "  systemctl --user list-timers $TIMER_NAME"
