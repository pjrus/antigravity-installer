# AGENTS.md

Guidelines for coding agents working in `antigravity-installer` (`antigravity-manager`).

## Project Overview
Pure-Rust (Edition 2024) Linux GUI installer, updater, uninstaller, and KDE/Linux system tray daemon for Google Antigravity (`~/Antigravity`) and the `agy` CLI. Shipped as a compiled binary or universal `x86_64` AppImage — **no shell scripts**.

## Architecture & Module Map
- [Cargo.toml](Cargo.toml): Root crate (`antigravity-manager`, Rust Edition 2024). Keep dependencies pure-Rust (`rustls-tls`, `zbus`, `ksni`, `eframe`, `flate2`, `tar`) so builds do not require `openssl-devel` or `dbus-devel` C headers.
- [src/main.rs](src/main.rs): Unified CLI + `eframe`/`egui` GUI entrypoint. Handles `--tray`, `--update`, `--install`, `--force`, `--uninstall`, `--remove-manager`, `--install-agy`, `--enable-tray`, `--disable-tray`, `--check-deps`, and the GUI window + uninstall confirmation modal.
- [src/installer.rs](src/installer.rs): Pure-Rust download discovery (`antigravity.google/download` HTML + JS bundles), streaming downloads with byte progress callbacks, `flate2` + `tar` extraction, atomic swap into `~/Antigravity`, `/proc` running-process detection, `$APPIMAGE`-aware self-installation, desktop entry generation, XDG autostart, legacy systemd cleanup, `agy` CLI install, and uninstall.
- [src/deps.rs](src/deps.rs): Parses `/etc/os-release` (Fedora/RHEL, Debian/Ubuntu, Arch, openSUSE), checks required shared libraries via `ldconfig -p` and CLI tools on `PATH`, and generates distro-specific install commands.
- [src/tray.rs](src/tray.rs): Native Linux `StatusNotifierItem` (`ksni`) system tray daemon with built-in 12:00 AM daily scheduler (`~/.local/state/antigravity-updater/last-auto-check`).
- [src/notify.rs](src/notify.rs): Native Linux D-Bus notifications (`org.freedesktop.Notifications`) via `zbus`, gated by screen-active/unlocked checks (`org.freedesktop.ScreenSaver.GetActive` / `loginctl`) with `notify-send` fallback.
- [packaging/](packaging/) & [.github/workflows/release-appimage.yml](.github/workflows/release-appimage.yml): AppImage desktop metadata, SVG icon, and `ubuntu-22.04` GitHub Actions release workflow triggered on `v*` tags.

## Key Invariants
1. **AppImage safety:** Inside an AppImage, `std::env::current_exe()` points to a temporary `/tmp/.mount_*` path. Always use `installer::persistent_manager_exe(&paths)` (which respects `$APPIMAGE` and `~/.local/bin/antigravity-manager`) for autostart, tray relaunch, and desktop actions.
2. **User data preservation:** Uninstall must never delete `~/.gemini` unless the user explicitly asks for it. Always block uninstall if `installer::is_antigravity_running` is true.
3. **No shell script regression:** Do not reintroduce `.sh` wrappers for installation, scheduling, or patching.

## Build & Verification
```bash
cargo build --release
./target/release/antigravity-manager --help
./target/release/antigravity-manager --check-deps
```

## Releases
Push a `v*` tag to trigger the AppImage build and GitHub Release:
```bash
git tag -a vX.Y.Z -m "vX.Y.Z"
git push origin vX.Y.Z
```
