#!/usr/bin/env bash
set -euo pipefail

REPO_URL="https://github.com/pjrus/antigravity-installer.git"
BIN_DIR="$HOME/.local/bin"
TARGET_BIN="$BIN_DIR/antigravity-manager"
UPDATE_LINK="$BIN_DIR/antigravity-update"
MIN_RUST_MAJOR=1
MIN_RUST_MINOR=85

TMP_DIR=""
TMP_BIN=""

cleanup() {
  [[ -n "$TMP_DIR" && -d "$TMP_DIR" ]] && rm -rf "$TMP_DIR"
  [[ -n "$TMP_BIN" && -e "$TMP_BIN" ]] && rm -f "$TMP_BIN"
}
on_error() {
  local exit_code=$?
  local line_no=$1
  echo "" >&2
  echo "Error: Installation failed at line $line_no (exit code $exit_code)." >&2
  echo "No existing installation was overwritten." >&2
  exit "$exit_code"
}
trap cleanup EXIT
trap 'on_error $LINENO' ERR

# Refuse to run as root (would install into /root/.local/bin and break user tray/autostart)
if [[ "${EUID:-$(id -u)}" -eq 0 ]]; then
  echo "Error: Do not run this script with sudo or as root." >&2
  echo "It installs into your user home directory (~/.local/bin and ~/Antigravity)." >&2
  exit 1
fi

detect_distro_family() {
  local id="" id_like="" combined=""
  if [[ -r /etc/os-release ]]; then
    id="$(grep -E '^ID=' /etc/os-release | head -n1 | cut -d= -f2- | tr -d '"' | tr '[:upper:]' '[:lower:]' || true)"
    id_like="$(grep -E '^ID_LIKE=' /etc/os-release | head -n1 | cut -d= -f2- | tr -d '"' | tr '[:upper:]' '[:lower:]' || true)"
  fi
  combined="$id $id_like"
  case "$combined" in
    *fedora*|*rhel*|*centos*|*rocky*|*alma*) echo "fedora" ;;
    *debian*|*ubuntu*|*mint*) echo "debian" ;;
    *arch*|*manjaro*|*endeavour*) echo "arch" ;;
    *suse*) echo "suse" ;;
    *) echo "other" ;;
  esac
}

print_prereq_hint() {
  local family
  family="$(detect_distro_family)"
  echo "" >&2
  echo "Install the required build dependencies for your distro:" >&2
  case "$family" in
    fedora)
      echo "  sudo dnf install -y rust cargo gcc git" >&2
      ;;
    debian)
      echo "  sudo apt update && sudo apt install -y cargo gcc git libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev" >&2
      ;;
    arch)
      echo "  sudo pacman -S --needed rust gcc git" >&2
      ;;
    suse)
      echo "  sudo zypper install -y rust cargo gcc git" >&2
      ;;
    *)
      echo "  Install Rust/Cargo (>= 1.85), gcc, and git using your package manager or https://rustup.rs" >&2
      ;;
  esac
}

missing_cmds=()
for cmd in cargo rustc gcc; do
  if ! command -v "$cmd" >/dev/null 2>&1; then
    missing_cmds+=("$cmd")
  fi
done

SCRIPT_DIR=""
if [[ -n "${BASH_SOURCE[0]:-}" && -f "${BASH_SOURCE[0]}" ]]; then
  SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

NEED_CLONE=0
if [[ -z "$SCRIPT_DIR" || ! -f "$SCRIPT_DIR/Cargo.toml" ]]; then
  NEED_CLONE=1
  if ! command -v git >/dev/null 2>&1; then
    missing_cmds+=("git")
  fi
fi

if [[ "${#missing_cmds[@]}" -gt 0 ]]; then
  echo "Error: Missing required build tool(s): ${missing_cmds[*]}" >&2
  print_prereq_hint
  exit 1
fi

# Verify rustc >= 1.85.0 (required for Rust Edition 2024)
RUSTC_VER="$(rustc --version | awk '{print $2}')"
RUST_MAJOR="${RUSTC_VER%%.*}"
RUST_REST="${RUSTC_VER#*.}"
RUST_MINOR="${RUST_REST%%.*}"

if [[ "$RUST_MAJOR" -lt "$MIN_RUST_MAJOR" ]] || \
   [[ "$RUST_MAJOR" -eq "$MIN_RUST_MAJOR" && "$RUST_MINOR" -lt "$MIN_RUST_MINOR" ]]; then
  echo "Error: Rust $RUSTC_VER is too old (Edition 2024 requires Rust >= ${MIN_RUST_MAJOR}.${MIN_RUST_MINOR})." >&2
  if command -v rustup >/dev/null 2>&1; then
    echo "Update Rust with:" >&2
    echo "  rustup update stable" >&2
  else
    echo "Install a newer Rust toolchain via rustup:" >&2
    echo "  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
  fi
  exit 1
fi

if [[ "$NEED_CLONE" -eq 1 ]]; then
  TMP_DIR="$(mktemp -d)"
  BUILD_DIR="$TMP_DIR/antigravity-installer"
  echo "Cloning $REPO_URL..."
  git clone --depth 1 "$REPO_URL" "$BUILD_DIR"
else
  BUILD_DIR="$SCRIPT_DIR"
  echo "Building from local repository: $BUILD_DIR"
fi

echo "Compiling antigravity-manager (release) with rustc $RUSTC_VER..."
cargo build --release --manifest-path "$BUILD_DIR/Cargo.toml"

BUILT_BIN="$BUILD_DIR/target/release/antigravity-manager"
if [[ ! -x "$BUILT_BIN" ]]; then
  echo "Error: Expected compiled binary at $BUILT_BIN, but it was not found." >&2
  exit 1
fi

# Atomic install via temp file + mv to avoid ETXTBSY if tray is currently running
mkdir -p "$BIN_DIR"
TRAY_WAS_RUNNING=0
if pgrep -f "antigravity-manager --tray" >/dev/null 2>&1; then
  TRAY_WAS_RUNNING=1
fi

TMP_BIN="$BIN_DIR/.antigravity-manager.tmp.$$"
install -m 755 "$BUILT_BIN" "$TMP_BIN"
mv -f "$TMP_BIN" "$TARGET_BIN"
TMP_BIN=""
ln -sfn "$TARGET_BIN" "$UPDATE_LINK"

echo "Installed: $TARGET_BIN"
echo "Symlink:   $UPDATE_LINK -> $TARGET_BIN"

if ! "$TARGET_BIN" --enable-tray; then
  echo "Warning: Could not enable tray autostart automatically. You can run 'antigravity-manager --enable-tray' later." >&2
fi

if [[ "$TRAY_WAS_RUNNING" -eq 1 ]]; then
  echo "Restarting running tray daemon with new binary..."
  pkill -f "antigravity-manager --tray" 2>/dev/null || true
  nohup "$TARGET_BIN" --tray >/dev/null 2>&1 &
fi

if [[ ":$PATH:" != *":$BIN_DIR:"* ]]; then
  echo ""
  echo "Note: $BIN_DIR is not in your PATH. Add it with:"
  echo "  echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.bashrc && source ~/.bashrc"
fi

echo ""
echo "Done! Launch the GUI with:"
echo "  antigravity-manager"
if [[ "$TRAY_WAS_RUNNING" -eq 0 ]]; then
  echo "Or start the background tray icon now with:"
  echo "  antigravity-manager --tray &"
fi
