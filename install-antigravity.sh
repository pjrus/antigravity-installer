#!/usr/bin/env bash
set -euo pipefail

INSTALL_DIR="${ANTIGRAVITY_DIR:-$HOME/Antigravity}"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
UPDATER_PATH="$BIN_DIR/antigravity-update"
SYMLINK_PATH="$BIN_DIR/antigravity"
DESKTOP_FILE="$APP_DIR/antigravity.desktop"
META_FILE="$INSTALL_DIR/.install-meta"
DOWNLOAD_PAGE="https://antigravity.google/download"

FORCE=0
SOURCE_OVERRIDE=""

usage() {
  cat <<EOF
Usage: $(basename "$0") [OPTIONS] [TARBALL_URL_OR_PATH]

Installs or updates Google Antigravity into $INSTALL_DIR and sets up
'$UPDATER_PATH' for one-command future updates.

Options:
  -f, --force    Reinstall/update even if already on the same version or running
  -h, --help     Show this help message

Examples:
  $(basename "$0")
  $(basename "$0") --force
  $(basename "$0") ~/Downloads/Antigravity.tar.gz
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    -f|--force)
      FORCE=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    -*)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
    *)
      SOURCE_OVERRIDE="$1"
      shift
      ;;
  esac
done

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Error: '$1' is required. On Fedora, install it with: sudo dnf install -y $1" >&2
    exit 1
  fi
}

require_cmd curl
require_cmd tar

detect_arch() {
  case "$(uname -m)" in
    x86_64|amd64) echo "linux-x64" ;;
    aarch64|arm64) echo "linux-arm64" ;;
    *)
      echo "Error: Unsupported architecture '$(uname -m)'." >&2
      exit 1
      ;;
  esac
}

discover_download_url() {
  local arch="$1"
  local html url js_files js

  html="$(curl -fsSL "$DOWNLOAD_PAGE")"

  # Check if the URL is directly in the HTML
  url="$(printf '%s\n' "$html" | grep -oE "https://[^\"'[:space:]]+${arch}[^\"'[:space:]]*\\.tar\\.gz" | head -n 1 || true)"
  if [[ -n "$url" ]]; then
    printf '%s\n' "$url"
    return 0
  fi

  # Otherwise inspect the main JS bundle(s) referenced by the download page
  js_files="$(printf '%s\n' "$html" | grep -oE '(main|chunk)-[A-Za-z0-9_-]+\.js' | sort -u || true)"
  for js in $js_files; do
    url="$(curl -fsSL "https://antigravity.google/${js}" | grep -oE "https://[^\"'[:space:]]+${arch}[^\"'[:space:]]*\\.tar\\.gz" | head -n 1 || true)"
    if [[ -n "$url" ]]; then
      printf '%s\n' "$url"
      return 0
    fi
  done

  return 1
}

find_binary() {
  local dir="$1"
  local candidate
  for candidate in \
    "$dir/antigravity" \
    "$dir/bin/antigravity" \
    "$dir/Antigravity" \
    "$dir/bin/Antigravity"; do
    if [[ -x "$candidate" && ! -d "$candidate" ]]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  return 1
}

find_icon() {
  local dir="$1"
  local candidate
  for candidate in \
    "$dir/resources/app/assets/icon.png" \
    "$dir/resources/app/resources/linux/code.png" \
    "$dir/resources/app/out/media/code-icon.svg"; do
    if [[ -f "$candidate" ]]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  find "$dir" -maxdepth 4 -type f \( -iname "*antigravity*.png" -o -iname "icon.png" \) 2>/dev/null | head -n 1 || true
}

if [[ "$FORCE" -eq 0 ]] && pgrep -f "$INSTALL_DIR/" >/dev/null 2>&1; then
  echo "Antigravity appears to be running from $INSTALL_DIR." >&2
  echo "Close it first, or re-run with --force." >&2
  exit 1
fi

ARCH="$(detect_arch)"
TMP_DIR="$(mktemp -d)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

TARBALL_PATH="$TMP_DIR/Antigravity.tar.gz"
SOURCE_ID=""

if [[ -n "$SOURCE_OVERRIDE" ]]; then
  if [[ -f "$SOURCE_OVERRIDE" ]]; then
    echo "Using local tarball: $SOURCE_OVERRIDE"
    cp "$SOURCE_OVERRIDE" "$TARBALL_PATH"
    SOURCE_ID="local:$(sha256sum "$TARBALL_PATH" | awk '{print $1}')"
  else
    echo "Downloading from provided URL: $SOURCE_OVERRIDE"
    curl -fL --progress-bar "$SOURCE_OVERRIDE" -o "$TARBALL_PATH"
    SOURCE_ID="$SOURCE_OVERRIDE"
  fi
else
  echo "Checking $DOWNLOAD_PAGE for latest $ARCH build..."
  if ! DOWNLOAD_URL="$(discover_download_url "$ARCH")"; then
    cat >&2 <<EOF
Error: Could not automatically find the $ARCH .tar.gz URL on $DOWNLOAD_PAGE.
You can download the Linux tarball manually from $DOWNLOAD_PAGE and run:
  $(basename "$0") ~/Downloads/Antigravity.tar.gz
EOF
    exit 1
  fi

  if [[ "$FORCE" -eq 0 && -f "$META_FILE" ]] && grep -Fxq "$DOWNLOAD_URL" "$META_FILE"; then
    echo "Antigravity is already up to date ($DOWNLOAD_URL)."
    exit 0
  fi

  echo "Downloading: $DOWNLOAD_URL"
  curl -fL --progress-bar "$DOWNLOAD_URL" -o "$TARBALL_PATH"
  SOURCE_ID="$DOWNLOAD_URL"
fi

EXTRACT_DIR="$TMP_DIR/extract"
mkdir -p "$EXTRACT_DIR"
echo "Extracting archive..."
tar -xzf "$TARBALL_PATH" -C "$EXTRACT_DIR"

# Flatten if the tarball contains a single top-level directory
shopt -s nullglob dotglob
entries=("$EXTRACT_DIR"/*)
shopt -u nullglob dotglob

if [[ "${#entries[@]}" -eq 1 && -d "${entries[0]}" ]]; then
  STAGE_DIR="${entries[0]}"
else
  STAGE_DIR="$EXTRACT_DIR"
fi

if ! find_binary "$STAGE_DIR" >/dev/null; then
  echo "Error: Could not find the antigravity executable inside the extracted archive." >&2
  exit 1
fi

BACKUP_DIR=""
if [[ -e "$INSTALL_DIR" ]]; then
  BACKUP_DIR="${INSTALL_DIR}.bak.$$"
  mv "$INSTALL_DIR" "$BACKUP_DIR"
fi

if mv "$STAGE_DIR" "$INSTALL_DIR"; then
  [[ -n "$BACKUP_DIR" ]] && rm -rf "$BACKUP_DIR"
else
  echo "Error: Failed to move extracted files to $INSTALL_DIR." >&2
  if [[ -n "$BACKUP_DIR" && -e "$BACKUP_DIR" ]]; then
    mv "$BACKUP_DIR" "$INSTALL_DIR"
  fi
  exit 1
fi

printf '%s\n' "$SOURCE_ID" > "$META_FILE"

mkdir -p "$BIN_DIR" "$APP_DIR"

# Install this script as 'antigravity-update' if not already running from it
SCRIPT_SELF="$(readlink -f "$0")"
if [[ "$SCRIPT_SELF" != "$UPDATER_PATH" ]]; then
  cp "$SCRIPT_SELF" "$UPDATER_PATH"
  chmod +x "$UPDATER_PATH"
fi

BINARY_PATH="$(find_binary "$INSTALL_DIR")"
ln -sfn "$BINARY_PATH" "$SYMLINK_PATH"

ICON_PATH="$(find_icon "$INSTALL_DIR")"
{
  echo "[Desktop Entry]"
  echo "Name=Antigravity"
  echo "Comment=Google Antigravity"
  echo "Exec=$BINARY_PATH %U"
  [[ -n "$ICON_PATH" ]] && echo "Icon=$ICON_PATH"
  echo "Terminal=false"
  echo "Type=Application"
  echo "Categories=Development;IDE;"
  echo "StartupWMClass=Antigravity"
  echo "Actions=Update;"
  echo ""
  echo "[Desktop Action Update]"
  echo "Name=Update Antigravity"
  echo "Exec=bash -c '\"$UPDATER_PATH\" && command -v notify-send >/dev/null 2>&1 && notify-send \"Antigravity\" \"Antigravity is up to date.\" || (command -v notify-send >/dev/null 2>&1 && notify-send -u critical \"Antigravity Update Failed\" \"Run antigravity-update in a terminal for details.\")'"
} > "$DESKTOP_FILE"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi

echo ""
echo "Installed Antigravity to: $INSTALL_DIR"
echo "Launcher symlink:         $SYMLINK_PATH"
echo "Updater command:          $UPDATER_PATH"
echo "Desktop entry:            $DESKTOP_FILE"

if [[ ":$PATH:" != *":$BIN_DIR:"* ]]; then
  echo ""
  echo "Note: $BIN_DIR is not in your current PATH."
  echo "Add it to ~/.bashrc with:"
  echo "  echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.bashrc && source ~/.bashrc"
fi

echo ""
echo "Future updates: run 'antigravity-update'"
