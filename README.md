# antigravity-installer

Installs Google Antigravity into `~/Antigravity` on Linux (including Fedora) without `sudo`, sets up `antigravity-update` for one-command updates, and includes a Rust (`eframe`/`egui` + `ksni` + `zbus`) GUI and system-tray updater.

## Install

```bash
./install-antigravity.sh
```

This will:
- Download the latest Linux `.tar.gz` (`linux-x64` or `linux-arm64`) from `https://antigravity.google/download`
- Extract it into `~/Antigravity`
- Symlink `~/.local/bin/antigravity`
- Install `~/.local/bin/antigravity-update`
- Create `~/.local/share/applications/antigravity.desktop`

## Rust GUI & System Tray Updater (with 12:00 AM Auto-Update)

Build and install the Rust GUI + KDE/Linux system tray daemon:

```bash
./patch-gui-updater.sh
```

This will:
- Compile `antigravity-updater-gui` in release mode and install it to `~/.local/bin/antigravity-update-gui`
- Enable `antigravity-update --gui` and point the desktop launcher's right-click **Update Antigravity** action to the GUI
- Set up XDG autostart (`~/.config/autostart/antigravity-updater-tray.desktop`) so the tray icon runs in the background on login
- Run daily **12:00 AM** update checks from the tray daemon, sending native Linux D-Bus notifications (`org.freedesktop.Notifications`) when your screen is active and unlocked

Manage the tray scheduler anytime with:

```bash
./setup-scheduler.sh --status   # Check tray process, autostart, and last 12 AM run
./setup-scheduler.sh --disable  # Stop tray, remove autostart, and clean up legacy systemd timer
./setup-scheduler.sh --enable   # Re-enable autostart and start tray
```

## CLI Update

```bash
antigravity-update
antigravity-update --force
antigravity-update --gui
antigravity-update ~/Downloads/Antigravity.tar.gz
```
