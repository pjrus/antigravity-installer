# antigravity-installer

Installs Google Antigravity into `~/Antigravity` on Linux (including Fedora) without `sudo`, and sets up `antigravity-update` for one-command future updates.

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

## Update

```bash
antigravity-update
```

Use `--force` to reinstall even if you are already on the latest build, or pass a local tarball/URL directly:

```bash
antigravity-update --force
antigravity-update ~/Downloads/Antigravity.tar.gz
```

## Auto-Update at 12:00 AM (systemd user timer)

Enable the daily midnight auto-update scheduler:

```bash
./setup-scheduler.sh
```

Manage the scheduler:

```bash
./setup-scheduler.sh --status   # Check timer status and logs
./setup-scheduler.sh --disable  # Stop and remove the timer
```

