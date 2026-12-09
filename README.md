# Antigravity Manager

A pure-Rust (Edition 2024) GUI installer, updater, uninstaller, and KDE/Linux system tray daemon for **Google Antigravity** (`~/Antigravity`) and the **`agy` CLI** — no shell scripts or `sudo` required.

## Features
- **All-in-one Rust binary & universal AppImage:**
  - Downloads and extracts the latest Linux `.tar.gz` (`linux-x64` / `linux-arm64`) in 100% pure Rust (`reqwest` + `flate2` + `tar`) with a live MB/% download progress bar.
  - Self-installs to `~/.local/bin/antigravity-manager` (or `~/.local/bin/antigravity-manager.AppImage` when run as an AppImage) with an `antigravity-update` symlink and right-click **Update Antigravity** desktop launcher action.
- **Native Distro Dependency Checks:**
  - Detects Fedora, Debian/Ubuntu, Arch, and openSUSE via `/etc/os-release`, checks required runtime libraries (`libnss3`, `libgbm`, `libgtk-3`, `libasound`, `libsecret`) and `git`, and shows a warning banner with a one-click copyable distro install command if anything is missing.
- **Background System Tray & 12:00 AM Auto-Update:**
  - Native `StatusNotifierItem` (`ksni`) tray icon for KDE Plasma and other Linux DEs.
  - Built-in daily **12:00 AM** auto-update scheduler with XDG autostart toggle right in the GUI.
  - Native D-Bus notifications (`org.freedesktop.Notifications`) that only appear when your screen is active and unlocked.
- **Safe Uninstall & `agy` CLI Support:**
  - Confirmation modal showing exact paths to remove while preserving your settings/auth in `~/.gemini`, with an optional checkbox to also remove the tray autostart & manager.
  - Optional one-click **Install `agy` CLI** button.

## Download (AppImage)
Download `AntigravityManager-x86_64.AppImage` from [GitHub Releases](https://github.com/pjrus/antigravity-installer/releases), make it executable, and run it:

```bash
chmod +x AntigravityManager-x86_64.AppImage
./AntigravityManager-x86_64.AppImage
```

When launched as an AppImage, it automatically copies itself to `~/.local/bin/antigravity-manager.AppImage` (with `antigravity-manager` and `antigravity-update` symlinks) so autostart, tray, and desktop actions keep working even if you delete the downloaded file.

## Build from Source

```bash
cargo run --release
```

## CLI Usage

```bash
antigravity-manager                     # Open GUI installer/updater
antigravity-manager --tray              # Run background system tray (12:00 AM auto-check)
antigravity-manager --update [--force]  # Headless CLI install/update
antigravity-manager --install-agy       # Install the agy CLI
antigravity-manager --uninstall         # Uninstall ~/Antigravity (preserves ~/.gemini)
antigravity-manager --check-deps        # Check native distro dependencies
antigravity-manager --enable-tray       # Enable XDG autostart & remove legacy systemd timer
antigravity-manager --disable-tray      # Disable XDG autostart & remove legacy systemd timer
```

## Publishing a New AppImage Release
Push a version tag (`v*`) to trigger the GitHub Actions workflow (`.github/workflows/release-appimage.yml`), which builds on `ubuntu-22.04` for wide glibc compatibility and attaches `AntigravityManager-x86_64.AppImage` to the GitHub Release:

```bash
git tag v0.2.0
git push origin v0.2.0
```
