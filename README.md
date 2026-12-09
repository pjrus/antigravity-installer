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

## Runtime Requirements for `./antigravity`

The default Linux `./antigravity` binary (Electron/Chromium-based) requires **glibc ≥ 2.28** (musl-only distros like Alpine require a glibc compatibility layer) plus the following native libraries and tools:

| Dependency | Library / Binary | Why it's needed |
| :--- | :--- | :--- |
| **GNU C Library** | `glibc >= 2.28` | Core C runtime for `./antigravity` |
| **NSS** | `libnss3.so` | Chromium TLS/certificate handling |
| **GBM & DRM** | `libgbm.so.1`, `libdrm.so.2` | GPU / Wayland rendering |
| **GTK 3** | `libgtk-3.so.0` | Electron file dialogs & desktop integration |
| **xkbcommon** | `libxkbcommon.so.0` | Wayland / X11 keyboard input |
| **D-Bus** | `libdbus-1.so.3` | Desktop notifications, tray & IPC |
| **ALSA** | `libasound.so.2` | Chromium audio subsystem |
| **libsecret** | `libsecret-1.so.0` | Secure login / credential storage |
| **Git** | `git` | Workspace & `agy` CLI repository workflows |
| **FUSE** *(AppImage only)* | `libfuse2` / `fuse` | Running `.AppImage` without `--appimage-extract-and-run` |

You can check all of these automatically with `antigravity-manager --check-deps` (or in the GUI banner). If any are missing:

- **Fedora:** `sudo dnf install -y nss mesa-libgbm libdrm gtk3 libxkbcommon dbus-libs alsa-lib libsecret git fuse`
- **Ubuntu / Debian:** `sudo apt update && sudo apt install -y libnss3 libgbm1 libdrm2 libgtk-3-0 libxkbcommon0 libdbus-1-3 libasound2 libsecret-1-0 git libfuse2`
- **Arch Linux:** `sudo pacman -S --needed nss mesa libdrm gtk3 libxkbcommon dbus alsa-lib libsecret git fuse2`
- **openSUSE:** `sudo zypper install -y mozilla-nss libgbm1 libdrm2 libgtk-3-0 libxkbcommon0 libdbus-1-3 libasound2 libsecret-1-0 git fuse`

## Download (AppImage)
Download `AntigravityManager-x86_64.AppImage` from [GitHub Releases](https://github.com/pjrus/antigravity-installer/releases), make it executable, and run it:

```bash
chmod +x AntigravityManager-x86_64.AppImage
./AntigravityManager-x86_64.AppImage
```

The AppImage runs portably by default without copying itself. If you want to integrate it, clicking **Integrate AppImage** in the GUI (or running `--install-manager`) copies it to `~/Applications/AntigravityManager.AppImage`, creates a lightweight `~/.local/bin/antigravity-manager` launcher script (+ `antigravity-update` symlink), and adds an app menu entry:

```bash
./AntigravityManager-x86_64.AppImage --install-manager
```

## Build & Install from Source

### 1. Prerequisites
You need **Rust 1.85+** (for Rust Edition 2024), `cargo`, and a C linker (`gcc`). Because HTTP (`rustls`), D-Bus (`zbus`), and tray (`ksni`) are pure Rust, you do **not** need `openssl-devel` or `dbus-devel`.

- **Fedora:**
  ```bash
  sudo dnf install -y rust cargo gcc
  ```
- **Ubuntu / Debian:**
  ```bash
  sudo apt update && sudo apt install -y cargo gcc libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev
  ```
- **Arch Linux:**
  ```bash
  sudo pacman -S --needed rust gcc
  ```
- **openSUSE:**
  ```bash
  sudo zypper install -y rust cargo gcc
  ```

### 2. Option A — One-command bootstrap script
```bash
curl -fsSL https://raw.githubusercontent.com/pjrus/antigravity-installer/main/install-from-source.sh | bash
```
Or from a cloned repo: `./install-from-source.sh`.

### 3. Option B — One-command install with Cargo
```bash
cargo install --git https://github.com/pjrus/antigravity-installer
antigravity-manager
```

### 4. Option C — Clone and compile manually
```bash
git clone https://github.com/pjrus/antigravity-installer.git
cd antigravity-installer
cargo build --release
./target/release/antigravity-manager
```

On first launch, `antigravity-manager` automatically self-installs to `~/.local/bin/antigravity-manager` and creates the `~/.local/bin/antigravity-update` symlink, so you can delete the build folder afterward if you like.

### 4. Make sure `~/.local/bin` is on your `PATH`
Fedora includes `~/.local/bin` in `PATH` by default. If `antigravity-manager` is not found in your terminal, add it to `~/.bashrc` (or `~/.zshrc`):

```bash
echo 'export PATH="$HOME/.local/bin:$HOME/.cargo/bin:$PATH"' >> ~/.bashrc
source ~/.bashrc
```

To enable the background tray icon and daily 12:00 AM auto-updater from the terminal (or toggle **Autostart Tray** inside the GUI):
```bash
antigravity-manager --enable-tray
antigravity-manager --tray &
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
