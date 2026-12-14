use crate::installer::{self, InstallOutcome, Paths};
use crate::notify::send_notification;
use chrono::{Local, NaiveDate, Timelike};
use ksni::blocking::TrayMethods;
use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

struct AntigravityTray {
    status: Arc<Mutex<String>>,
    busy: Arc<AtomicBool>,
    paths: Paths,
}

impl AntigravityTray {
    fn set_status(&self, msg: impl Into<String>) {
        if let Ok(mut guard) = self.status.lock() {
            *guard = msg.into();
        }
    }

    fn open_manager_window(&self) {
        if installer::is_gui_running(&self.paths) {
            send_notification(
                "Antigravity Manager",
                "Antigravity Manager is already open.",
                false,
                false,
            );
            return;
        }
        let exe = installer::persistent_manager_exe(&self.paths);
        let _ = Command::new(exe).spawn();
    }

    fn trigger_update(&self, force: bool, manual: bool) {
        if self.busy.swap(true, Ordering::SeqCst) {
            if manual {
                send_notification(
                    "Antigravity Manager",
                    "An update check is already in progress.",
                    false,
                    false,
                );
            }
            return;
        }

        let paths = self.paths.clone();
        let status_arc = Arc::clone(&self.status);
        let busy_arc = Arc::clone(&self.busy);

        thread::spawn(move || {
            installer::append_tray_log(
                &paths,
                if force {
                    "Tray: starting forced Antigravity update"
                } else {
                    "Tray: checking for Antigravity updates"
                },
            );
            let outcome = installer::install_or_update(&paths, force, None, None, |ev| {
                if let installer::ProgressEvent::Log(msg) = ev {
                    installer::append_tray_log(&paths, &msg);
                }
            });
            let now_str = Local::now().format("%H:%M").to_string();

            match outcome {
                InstallOutcome::Installed | InstallOutcome::Updated => {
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
                InstallOutcome::AlreadyUpToDate => {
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
                InstallOutcome::AppRunning => {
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
                InstallOutcome::Cancelled => {
                    if let Ok(mut s) = status_arc.lock() {
                        *s = format!("Cancelled ({now_str})");
                    }
                }
                InstallOutcome::Failed(err) => {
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

/// Generates a 32x32 ARGB32 tray icon (indigo rounded badge with white upward chevron).
fn generate_tray_icon() -> ksni::Icon {
    let size = 32usize;
    let mut data = Vec::with_capacity(size * size * 4);

    for y in 0..size {
        for x in 0..size {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;

            let dx = (fx - 16.0).abs() - 9.0;
            let dy = (fy - 16.0).abs() - 9.0;
            let outside = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - 7.0;

            if outside > 0.5 {
                data.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }

            let alpha = ((0.5 - outside).clamp(0.0, 1.0) * 255.0) as u8;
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
        "antigravity-manager".to_string()
    }

    fn title(&self) -> String {
        "Antigravity Manager".to_string()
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
        let sched_desc = if installer::read_auto_check(&self.paths) {
            format!(
                "Daily auto-check: {}",
                installer::format_hour(installer::read_schedule_hour(&self.paths))
            )
        } else {
            "Daily auto-check: Paused".to_string()
        };
        ksni::ToolTip {
            title: "Antigravity Manager".to_string(),
            description: format!("{status}\n{sched_desc}"),
            icon_name: String::new(),
            icon_pixmap: Vec::new(),
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.open_manager_window();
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
                label: if installer::read_auto_check(&self.paths) {
                    format!(
                        "Auto-check: Daily at {}",
                        installer::format_hour(installer::read_schedule_hour(&self.paths))
                    )
                } else {
                    "Auto-check: Paused".to_string()
                },
                enabled: false,
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: if installer::is_antigravity_running(&self.paths.install_dir) {
                    "Antigravity Running ✓".to_string()
                } else {
                    "Launch Antigravity".to_string()
                },
                enabled: installer::is_installed(&self.paths)
                    && !installer::is_antigravity_running(&self.paths.install_dir),
                activate: Box::new(|this: &mut Self| {
                    if let Err(e) = installer::launch_antigravity(&this.paths) {
                        send_notification("Antigravity", &e, false, false);
                    }
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: if installer::is_gui_running(&self.paths) {
                    "Manager Window Open ✓".to_string()
                } else {
                    "Open Manager Window".to_string()
                },
                activate: Box::new(|this: &mut Self| this.open_manager_window()),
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
            StandardItem {
                label: "Update Manager AppImage".to_string(),
                visible: installer::is_running_as_appimage(),
                activate: Box::new(|this: &mut Self| {
                    let paths = this.paths.clone();
                    thread::spawn(move || match installer::check_latest_manager_release() {
                        Some(rel) => match rel.appimage_url {
                            Some(url) => {
                                match installer::self_update_appimage(
                                    &paths,
                                    &url,
                                    rel.checksum_url.as_deref(),
                                    false,
                                    None,
                                    |_| {},
                                ) {
                                    Ok(new_exe) => {
                                        send_notification(
                                            "Antigravity Manager Updated",
                                            &format!(
                                                "Updated to {} — restarting tray...",
                                                rel.tag
                                            ),
                                            false,
                                            false,
                                        );
                                        let _ = fs::remove_file(&paths.tray_pid_file);
                                        let _ = Command::new(&new_exe).arg("--tray").spawn();
                                        std::process::exit(0);
                                    }
                                    Err(e) => send_notification(
                                        "Manager Update Failed",
                                        &e,
                                        true,
                                        false,
                                    ),
                                }
                            }
                            None => send_notification(
                                "Antigravity Manager",
                                &format!("Release {} has no AppImage asset yet.", rel.tag),
                                false,
                                false,
                            ),
                        },
                        None => send_notification(
                            "Antigravity Manager",
                            "Antigravity Manager is already up to date.",
                            false,
                            false,
                        ),
                    });
                }),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".to_string(),
                activate: Box::new(|this: &mut Self| {
                    let _ = fs::remove_file(&this.paths.tray_pid_file);
                    std::process::exit(0);
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

fn read_last_check_date(paths: &Paths) -> Option<NaiveDate> {
    let content = fs::read_to_string(&paths.state_file).ok()?;
    NaiveDate::parse_from_str(content.trim(), "%Y-%m-%d").ok()
}

fn write_last_check_date(paths: &Paths, date: NaiveDate) {
    if let Some(parent) = paths.state_file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&paths.state_file, date.format("%Y-%m-%d").to_string());
}

pub fn run_tray(paths: Paths) {
    if installer::is_tray_running(&paths) {
        eprintln!("Antigravity Manager tray is already running.");
        return;
    }
    if let Some(parent) = paths.tray_pid_file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&paths.tray_pid_file, std::process::id().to_string());

    let sched_str = installer::format_hour(installer::read_schedule_hour(&paths));
    let status = Arc::new(Mutex::new(format!("Idle ({sched_str} schedule active)")));
    let busy = Arc::new(AtomicBool::new(false));

    let tray = AntigravityTray {
        status: Arc::clone(&status),
        busy: Arc::clone(&busy),
        paths: paths.clone(),
    };

    let _handle = tray.spawn().expect("Failed to start system tray icon");

    if read_last_check_date(&paths).is_none() {
        write_last_check_date(&paths, Local::now().date_naive());
    }

    loop {
        thread::sleep(Duration::from_secs(30));
        if !installer::read_auto_check(&paths) {
            continue;
        }
        let now = Local::now();
        let today = now.date_naive();
        let target_hour = installer::read_schedule_hour(&paths);
        let last = read_last_check_date(&paths);
        if now.hour() >= target_hour
            && last.map(|d| d < today).unwrap_or(true)
            && !busy.swap(true, Ordering::SeqCst)
        {
            write_last_check_date(&paths, today);
            let now_str = now.format("%H:%M").to_string();
            installer::append_tray_log(&paths, "Scheduled daily check started");
            let outcome = installer::install_or_update(&paths, false, None, None, |ev| {
                if let installer::ProgressEvent::Log(msg) = ev {
                    installer::append_tray_log(&paths, &msg);
                }
            });
            match outcome {
                InstallOutcome::Installed | InstallOutcome::Updated => {
                    if let Ok(mut s) = status.lock() {
                        *s = format!("Updated ({now_str})");
                    }
                    send_notification(
                        "Antigravity Updated",
                        "Antigravity was updated during your scheduled daily check.",
                        false,
                        true,
                    );
                }
                InstallOutcome::AlreadyUpToDate => {
                    if let Ok(mut s) = status.lock() {
                        *s = format!("Up to date ({now_str})");
                    }
                }
                InstallOutcome::AppRunning => {
                    if let Ok(mut s) = status.lock() {
                        *s = format!("Skipped — app open ({now_str})");
                    }
                    send_notification(
                        "Antigravity Update Skipped",
                        "Close Antigravity to apply the scheduled update, or use Force Update from the tray.",
                        false,
                        true,
                    );
                }
                InstallOutcome::Cancelled => {}
                InstallOutcome::Failed(err) => {
                    if let Ok(mut s) = status.lock() {
                        *s = format!("Auto-update failed ({now_str})");
                    }
                    send_notification("Antigravity Auto-Update Failed", &err, true, true);
                }
            }
            if let Some(rel) = installer::check_latest_manager_release() {
                send_notification(
                    &format!("Antigravity Manager {} Available", rel.tag),
                    "Open Antigravity Manager or use 'Update Manager AppImage' from the tray.",
                    false,
                    true,
                );
            }
            busy.store(false, Ordering::SeqCst);
        }
    }
}
