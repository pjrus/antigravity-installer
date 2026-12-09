mod notify;
mod tray;

use chrono::Local;
use eframe::egui;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;

#[derive(Clone, Copy, PartialEq, Eq)]
enum UpdateState {
    Idle,
    Running,
    UpToDate,
    AppRunning,
    Failed,
}

enum WorkerMsg {
    Line(String),
    Done { code: i32, saw_running: bool, updated: bool },
}

struct UpdaterApp {
    state: UpdateState,
    status_text: String,
    installed_info: String,
    last_checked: String,
    logs: Vec<String>,
    rx: Option<Receiver<WorkerMsg>>,
    child: Arc<Mutex<Option<Child>>>,
    updater_path: PathBuf,
    install_dir: PathBuf,
    initial_args: Vec<String>,
    started_initial: bool,
    styled: bool,
}

impl UpdaterApp {
    fn new(initial_args: Vec<String>) -> Self {
        let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let updater_path = PathBuf::from(&home).join(".local/bin/antigravity-update");
        let install_dir = env::var("ANTIGRAVITY_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from(&home).join("Antigravity"));
        let installed_info = read_installed_info(&install_dir);
        Self {
            state: UpdateState::Idle,
            status_text: "Ready to check for updates".to_string(),
            installed_info,
            last_checked: "Not checked yet".to_string(),
            logs: Vec::new(),
            rx: None,
            child: Arc::new(Mutex::new(None)),
            updater_path,
            install_dir,
            initial_args,
            started_initial: false,
            styled: false,
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        if self.styled {
            return;
        }
        self.styled = true;

        let mut visuals = egui::Visuals::dark();
        visuals.window_fill = egui::Color32::from_rgb(16, 18, 26);
        visuals.panel_fill = egui::Color32::from_rgb(16, 18, 26);
        visuals.extreme_bg_color = egui::Color32::from_rgb(11, 13, 19);
        visuals.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(24, 27, 38);
        visuals.widgets.noninteractive.bg_stroke =
            egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(44, 49, 66));
        visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(34, 38, 54);
        visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(46, 52, 74);
        visuals.widgets.active.bg_fill = egui::Color32::from_rgb(60, 68, 96);
        visuals.selection.bg_fill = egui::Color32::from_rgb(79, 124, 255);
        visuals.window_corner_radius = egui::CornerRadius::same(10);
        ctx.set_visuals(visuals);
    }

    fn start_update(&mut self, ctx: &egui::Context, args: Vec<String>) {
        if self.state == UpdateState::Running {
            return;
        }

        if !self.updater_path.is_file() {
            self.state = UpdateState::Failed;
            self.status_text = "Updater script not found".to_string();
            self.logs.push(format!(
                "Missing {}. Run install-antigravity.sh first.",
                self.updater_path.display()
            ));
            return;
        }

        self.state = UpdateState::Running;
        self.status_text = if args.iter().any(|a| a == "--force" || a == "-f") {
            "Force updating Antigravity...".to_string()
        } else {
            "Checking for Antigravity updates...".to_string()
        };

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);

        let updater = self.updater_path.clone();
        let child_slot = Arc::clone(&self.child);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let spawn_res = Command::new(&updater)
                .args(&args)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn();

            let mut proc = match spawn_res {
                Ok(p) => p,
                Err(err) => {
                    let _ = tx.send(WorkerMsg::Line(format!("Failed to launch updater: {err}")));
                    let _ = tx.send(WorkerMsg::Done {
                        code: 1,
                        saw_running: false,
                        updated: false,
                    });
                    ctx_clone.request_repaint();
                    return;
                }
            };

            let stdout = proc.stdout.take();
            let stderr = proc.stderr.take();

            if let Ok(mut guard) = child_slot.lock() {
                *guard = Some(proc);
            }

            let saw_running = Arc::new(Mutex::new(false));
            let saw_installed = Arc::new(Mutex::new(false));

            let tx_err = tx.clone();
            let ctx_err = ctx_clone.clone();
            let saw_err_run = Arc::clone(&saw_running);
            let err_handle = stderr.map(|err_stream| {
                thread::spawn(move || {
                    let reader = BufReader::new(err_stream);
                    for line in reader.lines().map_while(Result::ok) {
                        for part in line.split('\r') {
                            let clean = part.trim();
                            if clean.is_empty() {
                                continue;
                            }
                            if clean.contains("appears to be running") {
                                if let Ok(mut f) = saw_err_run.lock() {
                                    *f = true;
                                }
                            }
                            let _ = tx_err.send(WorkerMsg::Line(clean.to_string()));
                            ctx_err.request_repaint();
                        }
                    }
                })
            });

            if let Some(out_stream) = stdout {
                let reader = BufReader::new(out_stream);
                for line in reader.lines().map_while(Result::ok) {
                    for part in line.split('\r') {
                        let clean = part.trim();
                        if clean.is_empty() {
                            continue;
                        }
                        if clean.contains("appears to be running") {
                            if let Ok(mut f) = saw_running.lock() {
                                *f = true;
                            }
                        }
                        if clean.contains("Installed Antigravity to:") {
                            if let Ok(mut f) = saw_installed.lock() {
                                *f = true;
                            }
                        }
                        let _ = tx.send(WorkerMsg::Line(clean.to_string()));
                        ctx_clone.request_repaint();
                    }
                }
            }

            if let Some(h) = err_handle {
                let _ = h.join();
            }

            let code = if let Ok(mut guard) = child_slot.lock() {
                if let Some(mut p) = guard.take() {
                    p.wait().map(|s| s.code().unwrap_or(1)).unwrap_or(1)
                } else {
                    1
                }
            } else {
                1
            };

            let was_running = saw_running.lock().map(|f| *f).unwrap_or(false);
            let was_updated = saw_installed.lock().map(|f| *f).unwrap_or(false);
            let _ = tx.send(WorkerMsg::Done {
                code,
                saw_running: was_running,
                updated: was_updated,
            });
            ctx_clone.request_repaint();
        });
    }

    fn poll_worker(&mut self) {
        let mut finished = None;
        if let Some(rx) = &self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    WorkerMsg::Line(line) => {
                        if line.starts_with("Downloading:") {
                            self.status_text = "Downloading latest Antigravity...".to_string();
                        } else if line.starts_with("Extracting archive") {
                            self.status_text = "Extracting into ~/Antigravity...".to_string();
                        }
                        self.logs.push(line);
                    }
                    WorkerMsg::Done {
                        code,
                        saw_running,
                        updated,
                    } => {
                        finished = Some((code, saw_running, updated));
                    }
                }
            }
        }

        if let Some((code, saw_running, updated)) = finished {
            self.rx = None;
            self.last_checked = Local::now().format("Last checked %H:%M:%S").to_string();
            self.installed_info = read_installed_info(&self.install_dir);

            if code == 0 {
                self.state = UpdateState::UpToDate;
                if updated {
                    self.status_text = "Antigravity updated successfully".to_string();
                    notify::send_notification(
                        "Antigravity Updated",
                        "Antigravity has been updated to the latest version.",
                        false,
                        false,
                    );
                } else {
                    self.status_text = "Antigravity is already up to date".to_string();
                }
            } else if saw_running {
                self.state = UpdateState::AppRunning;
                self.status_text =
                    "Antigravity is running — close it or click Force Update".to_string();
            } else {
                self.state = UpdateState::Failed;
                self.status_text = format!("Update failed (exit code {code})");
                notify::send_notification(
                    "Antigravity Update Failed",
                    "Check the updater log for details.",
                    true,
                    false,
                );
            }
        }
    }

    fn kill_child(&self) {
        if let Ok(mut guard) = self.child.lock() {
            if let Some(ref mut p) = *guard {
                let _ = p.kill();
            }
        }
    }
}

fn read_installed_info(install_dir: &PathBuf) -> String {
    let pkg_json = install_dir.join("resources/app/package.json");
    if let Ok(text) = fs::read_to_string(&pkg_json) {
        for line in text.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("\"version\":") {
                let ver = rest.trim().trim_matches(|c| c == '"' || c == ',');
                if !ver.is_empty() {
                    return format!("v{ver} • ~/Antigravity");
                }
            }
        }
    }
    if install_dir.exists() {
        "Installed • ~/Antigravity".to_string()
    } else {
        "Not installed yet • ~/Antigravity".to_string()
    }
}

fn line_color(line: &str) -> egui::Color32 {
    if line.starts_with("Error:") || line.contains("failed") {
        egui::Color32::from_rgb(252, 165, 165)
    } else if line.contains("appears to be running") || line.starts_with("Note:") {
        egui::Color32::from_rgb(252, 211, 77)
    } else if line.contains("Installed Antigravity") || line.contains("already up to date") {
        egui::Color32::from_rgb(110, 231, 183)
    } else {
        egui::Color32::from_rgb(200, 208, 226)
    }
}

impl eframe::App for UpdaterApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_theme(ctx);

        if !self.started_initial {
            self.started_initial = true;
            let args = self.initial_args.clone();
            self.start_update(ctx, args);
        }

        self.poll_worker();

        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(&ctx.style()).inner_margin(18.0))
            .show(ctx, |ui| {
                // Header row
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("Antigravity Updater")
                                .size(19.0)
                                .strong()
                                .color(egui::Color32::from_rgb(238, 241, 248)),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{} • {}",
                                self.installed_info, self.last_checked
                            ))
                            .size(11.5)
                            .color(egui::Color32::from_rgb(138, 146, 168)),
                        );
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (badge_text, badge_bg, badge_fg) = match self.state {
                            UpdateState::Idle => (
                                "IDLE",
                                egui::Color32::from_rgb(44, 49, 66),
                                egui::Color32::from_rgb(185, 192, 212),
                            ),
                            UpdateState::Running => (
                                "WORKING",
                                egui::Color32::from_rgb(30, 58, 110),
                                egui::Color32::from_rgb(130, 180, 255),
                            ),
                            UpdateState::UpToDate => (
                                "UP TO DATE",
                                egui::Color32::from_rgb(22, 74, 52),
                                egui::Color32::from_rgb(110, 231, 183),
                            ),
                            UpdateState::AppRunning => (
                                "APP OPEN",
                                egui::Color32::from_rgb(92, 62, 20),
                                egui::Color32::from_rgb(252, 211, 77),
                            ),
                            UpdateState::Failed => (
                                "ERROR",
                                egui::Color32::from_rgb(96, 28, 36),
                                egui::Color32::from_rgb(252, 165, 165),
                            ),
                        };

                        egui::Frame::new()
                            .fill(badge_bg)
                            .corner_radius(6.0)
                            .inner_margin(egui::Margin::symmetric(10, 4))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(badge_text)
                                        .size(11.0)
                                        .strong()
                                        .color(badge_fg),
                                );
                            });
                    });
                });

                ui.add_space(12.0);

                // Status + progress card
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(24, 27, 38))
                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(42, 47, 64)))
                    .corner_radius(8.0)
                    .inner_margin(12.0)
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(&self.status_text)
                                .size(13.5)
                                .color(egui::Color32::from_rgb(224, 229, 240)),
                        );
                        ui.add_space(8.0);

                        let (progress_val, animate) = match self.state {
                            UpdateState::Running => {
                                let t = (ctx.input(|i| i.time) * 0.65) % 1.0;
                                (t as f32, true)
                            }
                            UpdateState::UpToDate => (1.0, false),
                            _ => (0.0, false),
                        };
                        ui.add(egui::ProgressBar::new(progress_val).animate(animate));
                        if self.state == UpdateState::Running {
                            ctx.request_repaint();
                        }
                    });

                ui.add_space(10.0);

                // Log output card
                let avail_height = (ui.available_height() - 46.0).max(100.0);
                egui::Frame::new()
                    .fill(egui::Color32::from_rgb(11, 13, 19))
                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(38, 42, 56)))
                    .corner_radius(8.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height(avail_height)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                if self.logs.is_empty() {
                                    ui.label(
                                        egui::RichText::new("Waiting for output...")
                                            .monospace()
                                            .size(11.5)
                                            .color(egui::Color32::from_rgb(100, 108, 130)),
                                    );
                                } else {
                                    for line in &self.logs {
                                        ui.label(
                                            egui::RichText::new(line)
                                                .monospace()
                                                .size(11.5)
                                                .color(line_color(line)),
                                        );
                                    }
                                }
                            });
                    });

                ui.add_space(12.0);

                // Bottom action bar
                ui.horizontal(|ui| {
                    let is_busy = self.state == UpdateState::Running;

                    let check_btn =
                        egui::Button::new(egui::RichText::new("Check & Update").strong())
                            .fill(egui::Color32::from_rgb(66, 108, 245))
                            .corner_radius(6.0);
                    if ui.add_enabled(!is_busy, check_btn).clicked() {
                        self.start_update(ctx, Vec::new());
                    }

                    let force_btn = egui::Button::new("Force Update").corner_radius(6.0);
                    if ui.add_enabled(!is_busy, force_btn).clicked() {
                        self.start_update(ctx, vec!["--force".to_string()]);
                    }

                    let copy_btn = egui::Button::new("Copy Logs").corner_radius(6.0);
                    if ui.add_enabled(!self.logs.is_empty(), copy_btn).clicked() {
                        ctx.copy_text(self.logs.join("\n"));
                    }

                    let tray_btn = egui::Button::new("Start Tray").corner_radius(6.0);
                    if ui.add(tray_btn).clicked() {
                        if let Ok(exe) = env::current_exe() {
                            let _ = Command::new(exe).arg("--tray").spawn();
                            self.logs.push("Started system tray icon in background.".to_string());
                        }
                    }

                    let clear_btn = egui::Button::new("Clear").corner_radius(6.0);
                    if ui.add_enabled(!is_busy && !self.logs.is_empty(), clear_btn).clicked() {
                        self.logs.clear();
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let close_btn = egui::Button::new("Close").corner_radius(6.0);
                        if ui.add(close_btn).clicked() {
                            self.kill_child();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    });
                });
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.kill_child();
    }
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|a| a == "--tray") {
        tray::run_tray();
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([580.0, 380.0])
            .with_min_inner_size([480.0, 300.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Antigravity Updater",
        options,
        Box::new(|_cc| Ok(Box::new(UpdaterApp::new(args)))),
    )
}
