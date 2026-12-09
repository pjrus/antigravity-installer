#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
RUST_CRATE_DIR="$SCRIPT_DIR/antigravity-updater-gui"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
GUI_PATH="$BIN_DIR/antigravity-update-gui"
UPDATER_PATH="$BIN_DIR/antigravity-update"
DESKTOP_FILE="$APP_DIR/antigravity.desktop"

if ! command -v cargo >/dev/null 2>&1; then
  echo "Error: cargo (Rust toolchain) is required. On Fedora, install it with:" >&2
  echo "  sudo dnf install -y rust cargo gcc" >&2
  exit 1
fi

if [[ ! -f "$RUST_CRATE_DIR/Cargo.toml" ]]; then
  echo "Error: Rust project not found at $RUST_CRATE_DIR" >&2
  exit 1
fi

echo "Building Rust GUI updater (release)..."
cargo build --release --manifest-path "$RUST_CRATE_DIR/Cargo.toml"

mkdir -p "$BIN_DIR"
cp "$RUST_CRATE_DIR/target/release/antigravity-updater-gui" "$GUI_PATH"
chmod +x "$GUI_PATH"
echo "Installed Rust GUI updater: $GUI_PATH"

patch_installer_script() {
  local target="$1"
  [[ -f "$target" ]] || return 0

  python3 - "$target" "$GUI_PATH" <<'PYEOF'
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
gui_path = sys.argv[2]
text = path.read_text()
changed = False

if "--gui)" not in text:
    old_help = "  -f, --force    Reinstall/update even if already on the same version or running"
    new_help = (
        "  -g, --gui      Launch the graphical updater window\n"
        "  -f, --force    Reinstall/update even if already on the same version or running"
    )
    if old_help in text:
        text = text.replace(old_help, new_help, 1)
        changed = True

    old_case = "    -f|--force)\n      FORCE=1\n      shift\n      ;;"
    new_case = (
        "    -g|--gui)\n"
        "      shift\n"
        '      exec "$BIN_DIR/antigravity-update-gui" "$@"\n'
        "      ;;\n"
        "    -f|--force)\n"
        "      FORCE=1\n"
        "      shift\n"
        "      ;;"
    )
    if old_case in text:
        text = text.replace(old_case, new_case, 1)
        changed = True

old_exec_prefix = 'echo "Exec=bash -c'
for line in text.splitlines():
    if line.strip().startswith(old_exec_prefix) and "Update Antigravity" in text:
        text = text.replace(line, f'  echo "Exec=$BIN_DIR/antigravity-update-gui"', 1)
        changed = True
        break

if changed:
    path.write_text(text)
    print(f"Patched {path}")
else:
    print(f"Already up to date: {path}")
PYEOF
}

patch_installer_script "$SCRIPT_DIR/install-antigravity.sh"
patch_installer_script "$UPDATER_PATH"

if [[ -f "$SCRIPT_DIR/setup-scheduler.sh" ]]; then
  python3 - "$SCRIPT_DIR/setup-scheduler.sh" <<'PYEOF'
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
text = path.read_text()
old = 'Exec=bash -c \'"$UPDATER_PATH" && command -v notify-send >/dev/null 2>&1 && notify-send "Antigravity" "Antigravity is up to date." || (command -v notify-send >/dev/null 2>&1 && notify-send -u critical "Antigravity Update Failed" "Run antigravity-update in a terminal for details.")\''
new = 'Exec=$BIN_DIR/antigravity-update-gui'
if old in text:
    path.write_text(text.replace(old, new, 1))
    print(f"Patched {path}")
PYEOF
fi

if [[ -f "$DESKTOP_FILE" ]]; then
  python3 - "$DESKTOP_FILE" "$GUI_PATH" <<'PYEOF'
import pathlib
import sys

path = pathlib.Path(sys.argv[1])
gui_path = sys.argv[2]
lines = path.read_text().splitlines()
out = []
in_update_action = False
updated = False

for line in lines:
    if line.strip() == "[Desktop Action Update]":
        in_update_action = True
        out.append(line)
        continue
    if in_update_action and line.startswith("["):
        in_update_action = False
    if in_update_action and line.startswith("Exec="):
        out.append(f"Exec={gui_path}")
        updated = True
    else:
        out.append(line)

if updated:
    path.write_text("\n".join(out) + "\n")
    print(f"Updated desktop action in {path}")
PYEOF
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
  fi
fi

# Disable legacy systemd timer if present (the tray daemon now handles 12:00 AM checks)
if command -v systemctl >/dev/null 2>&1; then
  systemctl --user disable --now antigravity-update.timer 2>/dev/null || true
fi

# Set up XDG autostart for the background tray icon
AUTOSTART_DIR="$HOME/.config/autostart"
AUTOSTART_FILE="$AUTOSTART_DIR/antigravity-updater-tray.desktop"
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

# Start or restart the tray icon in the background
pkill -f "$GUI_PATH --tray" 2>/dev/null || true
nohup "$GUI_PATH" --tray >/dev/null 2>&1 &
echo "Started background tray icon ($GUI_PATH --tray)"

echo ""
echo "Rust GUI + Tray updater ready! Launch options:"
echo "  antigravity-update-gui          # Open GUI window"
echo "  antigravity-update-gui --tray   # Run background tray icon (autostarts on login)"
echo "  antigravity-update --gui        # Open GUI via CLI"
echo "Or right-click the Antigravity launcher icon -> Update Antigravity."
