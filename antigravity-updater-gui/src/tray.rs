use crate::notify::send_notification;
use chrono::{Local, NaiveDate};
use ksni::blocking::TrayMethods;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

struct AntigravityTray {
    status: Arc<Mutex<String>>,
    busy: Arc<AtomicBool>,
    updater_path: PathBuf,
}

impl AntigravityTray {
    fn set_status(&self, msg: impl Into<String>) {
        if let Ok(mut guard) = self.status.lock() {
            *guard = msg.into();
        }
    }

    fn trigger_update(&self, force: bool, manual: bool) {
        if self.busy.swap(true, Ordering::SeqCst) {
            if manual {
                send_notification(
                    "Antigravity Updater",
                    "An update check is already in progress.",
                    false,
                    false,
                );
            }
            return;
        }

        let updater = self.updater_path.clone();
        let status_arc = Arc::clone(&self.status);
        let busy_arc = Arc::clone(&self.busy);

        thread::spawn(move || {
            let result = run_updater_process(&updater, force);
            let now_str = Local::now().format("%H:%M").to_string();

            match result {
                UpdateOutcome::Updated => {
                    if let Ok(mut s) = status_arc.lock() {
                        *s = format!("Updated ({now_str})");
                    }
                    send_notification(
                        "Antigravity Updated",
                        "Antigravity has been updated to the latest version.",
                        false,
                        !manual,
                    );
                }
                UpdateOutcome::UpToDate => {
                    if let Ok(mut s) = status_arc.lock() {
                        *s = format!("Up to date ({now_str})");
                    }
                    if manual {
                        send_notification(
                            "Antigravity",
                            "Antigravity is already up to date.",
                            false,
                            false,
                        );
                    }
                }
                UpdateOutcome::AppRunning => {
                    if let Ok(mut s) = status_arc.lock() {
                        *s = format!("Skipped — app open ({now_str})");
                    }
                    send_notification(
                        "Antigravity Update Skipped",
                        "Antigravity is running. Close it or choose Force Update from the tray.",
                        false,
                        !manual,
                    );
                }
                UpdateOutcome::Failed(err) => {
                    if let Ok(mut s) = status_arc.lock() {
                        *s = format!("Update failed ({now_str})");
                    }
                    send_notification("Antigravity Update Failed", &err, true, !manual);
                }
            }

            busy_arc.store(false, Ordering::SeqCst);
        });
    }
}

enum UpdateOutcome {
    Updated,
    UpToDate,
    AppRunning,
    Failed(String),
}

fn run_updater_process(updater: &PathBuf, force: bool) -> UpdateOutcome {
    if !updater.is_file() {
        return UpdateOutcome::Failed(format!("Missing {}", updater.display()));
    }

    let mut cmd = Command::new(updater);
    if force {
        cmd.arg("--force");
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    match cmd.output() {
        Ok(out) => {
            let combined = format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            if out.status.success() {
                if combined.contains("already up to date") {
                    UpdateOutcome::UpToDate
                } else {
                    UpdateOutcome::Updated
                }
            } else if combined.contains("appears to be running") {
                UpdateOutcome::AppRunning
            } else {
                let last_line = combined
                    .lines()
                    .rev()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("Check updater logs in the GUI.")
                    .to_string();
                UpdateOutcome::Failed(last_line)
            }
        }
        Err(err) => UpdateOutcome::Failed(format!("Failed to start updater: {err}")),
    }
}

/// Generates a 32x32 ARGB32 tray icon (indigo rounded badge with white upward chevron).
fn generate_tray_icon() -> ksni::Icon {
    let size = 32usize;
    let mut data = Vec::with_capacity(size * size * 4);

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            // Rounded rect mask (radius 7)
            let dx = (fx - 16.0).abs() - 9.0;
            let dy = (fy - 16.0).abs() - 9.0;
            let outside = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 7.0;

            if outside > 0.5 {
                data.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }

            let alpha = ((0.5 - outside).clamp(0.0, 1.0) * 255.0) as u8;

            // Upward chevron/arrow in center
            let cx = (fx - 16.0).abs();
            let in_chevron = (fy >= 8.0 && fy <= 19.0 && (cx - (fy - 8.5)).abs() <= 2.3)
                || (cx <= 2.2 && fy >= 12.0 && fy <= 24.0);

            if in_chevron {
                data.extend_from_slice(&[alpha, 245, 247, 255]);
            } else {
                let t = fy / size as f32;
                let r = (66.0 + t * 28.0) as u8;
                let g = (108.0 - t * 26.0) as u8;
                let b = 245u8;
                data.extend_from_slice(&[alpha, r, g, b]);
            }
        }
    }

    ksni::Icon {
        width: size as i32,
        height: size as i32,
        data,
    }
}

impl ksni::Tray for AntigravityTray {
    fn id(&self) -> String {
        "antigravity-updater".to_string()
    }

    fn title(&self) -> String {
        "Antigravity Updater".to_string()
    }

    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![generate_tray_icon()]
    }

    fn tool_tip(&self) -> ksni::ToolTip {
        let status = self
            .status
            .lock()
            .map(|s| s.clone())
            .unwrap_or_else(|_| "Ready".to_string());
        ksni::ToolTip {
            title: "Antigravity Updater".to_string(),
            description: format!("{status}\nDaily auto-check: 12:00 AM"),
            icon_name: String::new(),
            icon_pixmap: Vec::new(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        if let Ok(exe) = env::current_exe() {
            let _ = Command::new(exe).spawn();
        }
    }

    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::*;
        let status_label = self
            .status
            .lock()
            .map(|s| format!("Status: {s}"))
            .unwrap_or_else(|_| "Status: Ready".to_string());

        vec![
            StandardItem {
                label: status_label,
                enabled: false,
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Auto-check: Daily at 12:00 AM".to_string(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Open Updater Window".to_string(),
                activate: Box::new(|_| {
                    if let Ok(exe) = env::current_exe() {
                        let _ = Command::new(exe).spawn();
                    }
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Check for Updates".to_string(),
                activate: Box::new(|this: &mut Self| {
                    this.set_status("Checking...");
                    this.trigger_update(false, true);
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Force Update".to_string(),
                activate: Box::new(|this: &mut Self| {
                    this.set_status("Force updating...");
                    this.trigger_update(true, true);
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".to_string(),
                activate: Box::new(|_| std::process::exit(0)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

fn state_file_path() -> PathBuf {
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".local/state/antigravity-updater/last-auto-check")
}

fn read_last_check_date() -> Option<NaiveDate> {
    let content = fs::read_to_string(state_file_path()).ok()?;
    NaiveDate::parse_from_str(content.trim(), "%Y-%m-%d").ok()
}

fn write_last_check_date(date: NaiveDate) {
    let path = state_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(path, date.format("%Y-%m-%d").to_string());
}

pub fn run_tray() {
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
    let updater_path = PathBuf::from(home).join(".local/bin/antigravity-update");
    let status = Arc::new(Mutex::new("Idle (12:00 AM schedule active)".to_string()));
    let busy = Arc::new(AtomicBool::new(false));

    let tray = AntigravityTray {
        status: Arc::clone(&status),
        busy: Arc::clone(&busy),
        updater_path: updater_path.clone(),
    };

    let _handle = tray.spawn().expect("Failed to start system tray icon");

    // Record today on first run so launching mid-day waits for 12:00 AM,
    // while subsequent days trigger at 00:00 (or on wake if missed).
    if read_last_check_date().is_none() {
        write_last_check_date(Local::now().date_naive());
    }

    loop {
        thread::sleep(Duration::from_secs(30));
        let today = Local::now().date_naive();
        let last = read_last_check_date();
        if last.map(|d| d < today).unwrap_or(true) && !busy.swap(true, Ordering::SeqCst) {
            write_last_check_date(today);
            let now_str = Local::now().format("%H:%M").to_string();
            let outcome = run_updater_process(&updater_path, false);
            match outcome {
                UpdateOutcome::Updated => {
                    if let Ok(mut s) = status.lock() {
                        *s = format!("Updated ({now_str})");
                    }
                    send_notification(
                        "Antigravity Updated",
                        "Antigravity was updated during your 12:00 AM check.",
                        false,
                        true,
                    );
                }
                UpdateOutcome::UpToDate => {
                    if let Ok(mut s) = status.lock() {
                        *s = format!("Up to date ({now_str})");
                    }
                }
                UpdateOutcome::AppRunning => {
                    if let Ok(mut s) = status.lock() {
                        *s = format!("Skipped — app open ({now_str})");
                    }
                    send_notification(
                        "Antigravity Update Skipped",
                        "Close Antigravity to apply the 12:00 AM update, or use Force Update from the tray.",
                        false,
                        true,
                    );
                }
                UpdateOutcome::Failed(err) => {
                    if let Ok(mut s) = status.lock() {
                        *s = format!("Auto-update failed ({now_str})");
                    }
                    send_notification("Antigravity Auto-Update Failed", &err, true, true);
                }
            }
            busy.store(false, Ordering::SeqCst);
        }
    }
}
