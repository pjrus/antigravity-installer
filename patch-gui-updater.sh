#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BIN_DIR="$HOME/.local/bin"
APP_DIR="$HOME/.local/share/applications"
GUI_PATH="$BIN_DIR/antigravity-update-gui"
UPDATER_PATH="$BIN_DIR/antigravity-update"
DESKTOP_FILE="$APP_DIR/antigravity.desktop"

if ! python3 -c "import tkinter" >/dev/null 2>&1; then
  echo "Error: python3-tkinter is required. On Fedora, install it with:" >&2
  echo "  sudo dnf install -y python3-tkinter" >&2
  exit 1
fi

mkdir -p "$BIN_DIR"

cat > "$GUI_PATH" <<'PYEOF'
#!/usr/bin/env python3
"""Bare-minimum Tkinter GUI wrapper for antigravity-update."""

import os
import queue
import subprocess
import sys
import threading
import tkinter as tk
from tkinter import ttk

UPDATER = os.path.expanduser("~/.local/bin/antigravity-update")


class UpdaterApp:
    def __init__(self, root: tk.Tk, extra_args: list[str]) -> None:
        self.root = root
        self.root.title("Antigravity Updater")
        self.root.geometry("480x270")
        self.root.minsize(400, 220)

        self.proc: subprocess.Popen[str] | None = None
        self.queue: queue.Queue[tuple[str, object]] = queue.Queue()

        frame = ttk.Frame(root, padding=12)
        frame.pack(fill=tk.BOTH, expand=True)

        self.status_var = tk.StringVar(value="Starting update check...")
        ttk.Label(frame, textvariable=self.status_var, font=("sans-serif", 10, "bold")).pack(
            anchor="w", pady=(0, 6)
        )

        self.progress = ttk.Progressbar(frame, mode="indeterminate")
        self.progress.pack(fill=tk.X, pady=(0, 8))

        log_frame = ttk.Frame(frame)
        log_frame.pack(fill=tk.BOTH, expand=True, pady=(0, 8))

        self.log = tk.Text(
            log_frame,
            height=8,
            wrap="word",
            state="disabled",
            font=("monospace", 9),
        )
        scrollbar = ttk.Scrollbar(log_frame, command=self.log.yview)
        self.log.configure(yscrollcommand=scrollbar.set)
        self.log.pack(side=tk.LEFT, fill=tk.BOTH, expand=True)
        scrollbar.pack(side=tk.RIGHT, fill=tk.Y)

        btn_frame = ttk.Frame(frame)
        btn_frame.pack(fill=tk.X)

        self.force_btn = ttk.Button(
            btn_frame,
            text="Force Update",
            command=lambda: self.start_update(["--force"]),
            state="disabled",
        )
        self.force_btn.pack(side=tk.LEFT)

        self.close_btn = ttk.Button(btn_frame, text="Close", command=self.on_close)
        self.close_btn.pack(side=tk.RIGHT)

        self.root.protocol("WM_DELETE_WINDOW", self.on_close)
        self.root.after(100, self.poll_queue)
        self.start_update(extra_args)

    def append_log(self, text: str) -> None:
        self.log.configure(state="normal")
        self.log.insert(tk.END, text + "\n")
        self.log.see(tk.END)
        self.log.configure(state="disabled")

    def start_update(self, args: list[str]) -> None:
        if self.proc is not None and self.proc.poll() is None:
            return
        if not os.path.isfile(UPDATER):
            self.status_var.set("Updater not found")
            self.append_log(f"Missing {UPDATER}. Run install-antigravity.sh first.")
            return

        self.force_btn.configure(state="disabled")
        self.status_var.set("Running antigravity-update...")
        self.progress.start(12)
        threading.Thread(target=self.run_worker, args=(args,), daemon=True).start()

    def run_worker(self, args: list[str]) -> None:
        try:
            self.proc = subprocess.Popen(
                [UPDATER, *args],
                stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT,
                text=True,
                bufsize=1,
            )
            assert self.proc.stdout is not None
            saw_running = False
            for raw_line in self.proc.stdout:
                line = raw_line.replace("\r", "\n").strip()
                if not line:
                    continue
                if "appears to be running" in line:
                    saw_running = True
                self.queue.put(("line", line))
            rc = self.proc.wait()
            self.queue.put(("done", (rc, saw_running)))
        except Exception as exc:
            self.queue.put(("line", f"Error: {exc}"))
            self.queue.put(("done", (1, False)))

    def poll_queue(self) -> None:
        try:
            while True:
                kind, payload = self.queue.get_nowait()
                if kind == "line":
                    self.append_log(str(payload))
                elif kind == "done":
                    rc, saw_running = payload  # type: ignore[misc]
                    self.progress.stop()
                    self.force_btn.configure(state="normal")
                    if rc == 0:
                        self.status_var.set("Done — Antigravity is up to date")
                    elif saw_running:
                        self.status_var.set("Antigravity is running (click Force Update to override)")
                    else:
                        self.status_var.set(f"Update failed (exit code {rc})")
        except queue.Empty:
            pass
        self.root.after(100, self.poll_queue)

    def on_close(self) -> None:
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()
        self.root.destroy()


def main() -> None:
    root = tk.Tk()
    UpdaterApp(root, sys.argv[1:])
    root.mainloop()


if __name__ == "__main__":
    main()
PYEOF
chmod +x "$GUI_PATH"
echo "Installed GUI updater: $GUI_PATH"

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

# 1. Add --gui flag handling if not already present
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

# 2. Point [Desktop Action Update] Exec to antigravity-update-gui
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

# Patch setup-scheduler.sh desktop action fallback if present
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

# Patch existing ~/.local/share/applications/antigravity.desktop if present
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

echo ""
echo "GUI updater ready! Launch it with:"
echo "  antigravity-update-gui"
echo "  antigravity-update --gui"
echo "Or right-click the Antigravity launcher icon -> Update Antigravity."
