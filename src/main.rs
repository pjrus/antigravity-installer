mod deps;
mod installer;
mod notify;
mod tray;

use chrono::Local;
use deps::DependencyReport;
use eframe::egui;
use installer::{CheckOutcome, InstallOutcome, ManagerRelease, Paths, PidLockGuard, ProgressEvent};
use std::env;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppState {
    Idle,
    Working,
    UpToDate,
    UpdateAvailable,
    AppRunning,
    Error,
}

enum WorkerMsg {
    Event(ProgressEvent),
    CheckDone(CheckOutcome),
    InstallDone(InstallOutcome),
    ManagerUpdateDone(Result<Option<PathBuf>, String>),
    AgyDone(Result<(), String>),
    UninstallDone(Result<bool, String>),
}

const SOURCE_UPDATE_CMD: &str =
    "curl -fsSL https://raw.githubusercontent.com/pjrus/antigravity-installer/main/install-from-source.sh | bash";

struct ManagerApp {
    paths: Paths,
    gui_lock: Option<PidLockGuard>,
    deps_report: DependencyReport,
    state: AppState,
    status_text: String,
    installed: bool,
    app_running: bool,
    installed_version: Option<String>,
    manager_installed: bool,
    agy_installed: bool,
    autostart_enabled: bool,
    auto_check_enabled: bool,
    schedule_hour: u32,
    no_sandbox: bool,
    wayland: bool,
    apparmor_restricted: bool,
    tray_running: bool,
    pending_update_url: Option<String>,
    just_finished_install: bool,
    close_after_cancel: bool,
    last_status_poll: Instant,
    cancel_flag: Arc<AtomicBool>,
    manager_update: Option<ManagerRelease>,
    manager_update_rx: Option<Receiver<Option<ManagerRelease>>>,
    updated_manager_exe: Option<PathBuf>,
    manual_source: String,
    last_checked: String,
    download_progress: Option<(u64, Option<u64>)>,
    download_started: Option<Instant>,
    extracting: bool,
    logs: Vec<String>,
    rx: Option<Receiver<WorkerMsg>>,
    show_uninstall_modal: bool,
    uninstall_remove_manager: bool,
    styled: bool,
    auto_started: bool,
    initial_force: bool,
    initial_source: Option<String>,
}

impl ManagerApp {
    fn new(
        gui_lock: PidLockGuard,
        initial_force: bool,
        initial_source: Option<String>,
    ) -> Self {
        let paths = Paths::resolve();
        let deps_report = deps::check_dependencies();
        let installed = installer::is_installed(&paths);
        let app_running = installer::is_antigravity_running(&paths.install_dir);
        let installed_version = installer::read_installed_version(&paths.install_dir);
        let manager_installed = installer::is_manager_installed(&paths);
        let agy_installed = installer::is_agy_cli_installed(&paths);
        let autostart_enabled = installer::is_autostart_enabled(&paths);
        let auto_check_enabled = installer::read_auto_check(&paths);
        let schedule_hour = installer::read_schedule_hour(&paths);
        let no_sandbox = installer::read_no_sandbox(&paths);
        let wayland = installer::read_wayland(&paths);
        let apparmor_restricted = installer::is_apparmor_userns_restricted();
        let tray_running = installer::is_tray_running(&paths);

        let (mtx, mrx) = mpsc::channel();
        thread::spawn(move || {
            let _ = mtx.send(installer::check_latest_manager_release());
        });

        let status_text = if installed {
            "Ready to check for updates".to_string()
        } else {
            "Antigravity is not installed yet — click Install Antigravity".to_string()
        };

        Self {
            paths,
            gui_lock: Some(gui_lock),
            deps_report,
            state: AppState::Idle,
            status_text,
            installed,
            app_running,
            installed_version,
            manager_installed,
            agy_installed,
            autostart_enabled,
            auto_check_enabled,
            schedule_hour,
            no_sandbox,
            wayland,
            apparmor_restricted,
            tray_running,
            pending_update_url: None,
            just_finished_install: false,
            close_after_cancel: false,
            last_status_poll: Instant::now(),
            cancel_flag: Arc::new(AtomicBool::new(false)),
            manager_update: None,
            manager_update_rx: Some(mrx),
            updated_manager_exe: None,
            manual_source: String::new(),
            last_checked: "Not checked yet".to_string(),
            download_progress: None,
            download_started: None,
            extracting: false,
            logs: Vec::new(),
            rx: None,
            show_uninstall_modal: false,
            uninstall_remove_manager: false,
            styled: false,
            auto_started: false,
            initial_force,
            initial_source,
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

    fn refresh_status(&mut self) {
        self.installed = installer::is_installed(&self.paths);
        self.app_running = installer::is_antigravity_running(&self.paths.install_dir);
        self.installed_version = installer::read_installed_version(&self.paths.install_dir);
        self.manager_installed = installer::is_manager_installed(&self.paths);
        self.agy_installed = installer::is_agy_cli_installed(&self.paths);
        self.autostart_enabled = installer::is_autostart_enabled(&self.paths);
        self.tray_running = installer::is_tray_running(&self.paths);
    }

    fn poll_live_process_status(&mut self) {
        if self.last_status_poll.elapsed() < Duration::from_secs(2) {
            return;
        }
        self.last_status_poll = Instant::now();
        self.app_running = installer::is_antigravity_running(&self.paths.install_dir);
        self.tray_running = installer::is_tray_running(&self.paths);
        if self.state == AppState::AppRunning && !self.app_running {
            self.state = AppState::Idle;
            self.status_text = "Antigravity closed — ready to update".to_string();
        }
    }

    fn request_safe_close(&mut self, ctx: &egui::Context) {
        if self.state == AppState::Working {
            if self.download_progress.is_some() {
                self.cancel_flag.store(true, Ordering::SeqCst);
                self.close_after_cancel = true;
                self.status_text = "Cancelling download before closing...".to_string();
            } else {
                self.status_text =
                    "Please wait — finishing installation safely before closing...".to_string();
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        } else {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn start_check_only(&mut self, ctx: &egui::Context) {
        if self.state == AppState::Working {
            return;
        }
        self.state = AppState::Working;
        self.download_progress = None;
        self.extracting = false;
        self.pending_update_url = None;
        self.status_text = "Checking for Antigravity updates...".to_string();

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let paths = self.paths.clone();
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let res = installer::check_for_update(&paths);
            let _ = tx.send(WorkerMsg::CheckDone(res));
            ctx_clone.request_repaint();
        });
    }

    fn start_install_or_update(&mut self, ctx: &egui::Context, force: bool, source: Option<String>) {
        if self.state == AppState::Working {
            return;
        }
        self.state = AppState::Working;
        self.download_progress = None;
        self.extracting = false;
        self.just_finished_install = false;
        self.status_text = if !self.installed {
            "Installing Antigravity into ~/Antigravity...".to_string()
        } else if force {
            "Force reinstalling Antigravity...".to_string()
        } else {
            "Checking for Antigravity updates...".to_string()
        };

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.cancel_flag.store(false, Ordering::SeqCst);
        let cancel_clone = Arc::clone(&self.cancel_flag);
        let paths = self.paths.clone();
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let outcome = installer::install_or_update(
                &paths,
                force,
                source.as_deref(),
                Some(&cancel_clone),
                |ev| {
                    let _ = tx.send(WorkerMsg::Event(ev));
                    ctx_clone.request_repaint();
                },
            );
            let _ = tx.send(WorkerMsg::InstallDone(outcome));
            ctx_clone.request_repaint();
        });
    }

    fn start_close_and_update(&mut self, ctx: &egui::Context) {
        if self.state == AppState::Working {
            return;
        }
        self.state = AppState::Working;
        self.download_progress = None;
        self.extracting = false;
        self.just_finished_install = false;
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.status_text = "Closing Antigravity gracefully...".to_string();
        self.logs
            .push("Sending SIGTERM to Antigravity and waiting for clean exit...".to_string());

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let paths = self.paths.clone();
        let cancel_clone = Arc::clone(&self.cancel_flag);
        let pending_url = self.pending_update_url.clone();
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            if let Err(e) = installer::close_antigravity_gracefully(&paths.install_dir, 5) {
                let _ = tx.send(WorkerMsg::Event(ProgressEvent::Log(format!("Error: {e}"))));
                let _ = tx.send(WorkerMsg::InstallDone(InstallOutcome::Failed(e)));
                ctx_clone.request_repaint();
                return;
            }
            let _ = tx.send(WorkerMsg::Event(ProgressEvent::Log(
                "Antigravity closed cleanly. Starting update...".into(),
            )));
            ctx_clone.request_repaint();

            let outcome = installer::install_or_update(
                &paths,
                false,
                pending_url.as_deref(),
                Some(&cancel_clone),
                |ev| {
                    let _ = tx.send(WorkerMsg::Event(ev));
                    ctx_clone.request_repaint();
                },
            );
            let _ = tx.send(WorkerMsg::InstallDone(outcome));
            ctx_clone.request_repaint();
        });
    }

    fn start_manager_self_update(
        &mut self,
        ctx: &egui::Context,
        known_release: Option<ManagerRelease>,
    ) {
        if self.state == AppState::Working {
            return;
        }
        self.state = AppState::Working;
        self.download_progress = None;
        self.extracting = false;
        self.cancel_flag.store(false, Ordering::SeqCst);
        self.status_text = if known_release.is_some() {
            "Updating Antigravity Manager AppImage...".to_string()
        } else {
            "Checking GitHub Releases for Antigravity Manager update...".to_string()
        };

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let paths = self.paths.clone();
        let cancel_clone = Arc::clone(&self.cancel_flag);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let rel = match known_release {
                Some(r) => r,
                None => match installer::check_latest_manager_release() {
                    Some(r) => {
                        let _ = tx.send(WorkerMsg::Event(ProgressEvent::Log(format!(
                            "Found newer Antigravity Manager {}",
                            r.tag
                        ))));
                        ctx_clone.request_repaint();
                        r
                    }
                    None => {
                        let _ = tx.send(WorkerMsg::Event(ProgressEvent::Log(format!(
                            "Antigravity Manager v{} is already up to date.",
                            env!("CARGO_PKG_VERSION")
                        ))));
                        let _ = tx.send(WorkerMsg::ManagerUpdateDone(Ok(None)));
                        ctx_clone.request_repaint();
                        return;
                    }
                },
            };

            let Some(url) = rel.appimage_url else {
                let _ = tx.send(WorkerMsg::ManagerUpdateDone(Err(format!(
                    "Release {} has no AppImage asset yet.",
                    rel.tag
                ))));
                ctx_clone.request_repaint();
                return;
            };

            let res = installer::self_update_appimage(
                &paths,
                &url,
                rel.checksum_url.as_deref(),
                true,
                Some(&cancel_clone),
                |ev| {
                    let _ = tx.send(WorkerMsg::Event(ev));
                    ctx_clone.request_repaint();
                },
            )
            .map(Some);
            let _ = tx.send(WorkerMsg::ManagerUpdateDone(res));
            ctx_clone.request_repaint();
        });
    }

    fn format_diagnostics(&self) -> String {
        installer::format_status_summary(&self.paths, &self.deps_report)
    }

    fn start_agy_install(&mut self, ctx: &egui::Context) {
        if self.state == AppState::Working {
            return;
        }
        self.state = AppState::Working;
        self.download_progress = None;
        self.extracting = true;
        self.status_text = "Installing agy CLI...".to_string();

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let res = installer::install_agy_cli(|ev| {
                let _ = tx.send(WorkerMsg::Event(ev));
                ctx_clone.request_repaint();
            });
            let _ = tx.send(WorkerMsg::AgyDone(res));
            ctx_clone.request_repaint();
        });
    }

    fn start_uninstall(&mut self, ctx: &egui::Context, remove_manager: bool) {
        if self.state == AppState::Working {
            return;
        }
        self.state = AppState::Working;
        self.download_progress = None;
        self.extracting = true;
        self.status_text = "Uninstalling Antigravity...".to_string();

        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let paths = self.paths.clone();
        let ctx_clone = ctx.clone();

        thread::spawn(move || {
            let res = installer::uninstall_antigravity(&paths, remove_manager, |ev| {
                let _ = tx.send(WorkerMsg::Event(ev));
                ctx_clone.request_repaint();
            })
            .map(|_| remove_manager);
            let _ = tx.send(WorkerMsg::UninstallDone(res));
            ctx_clone.request_repaint();
        });
    }

    fn poll_worker(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.manager_update_rx {
            if let Ok(found) = rx.try_recv() {
                self.manager_update = found;
                self.manager_update_rx = None;
            }
        }

        let mut done_check = None;
        let mut done_install = None;
        let mut done_mgr_update = None;
        let mut done_agy = None;
        let mut done_uninstall = None;

        if let Some(rx) = &self.rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    WorkerMsg::Event(ProgressEvent::Log(line)) => self.logs.push(line),
                    WorkerMsg::Event(ProgressEvent::Status(s)) => self.status_text = s,
                    WorkerMsg::Event(ProgressEvent::Download { downloaded, total }) => {
                        self.extracting = false;
                        self.download_progress = Some((downloaded, total));
                        let started = *self.download_started.get_or_insert_with(Instant::now);
                        let elapsed = started.elapsed().as_secs_f64().max(0.1);
                        let mb = downloaded as f64 / (1024.0 * 1024.0);
                        let speed = mb / elapsed;
                        if let Some(tot) = total {
                            let tot_mb = tot as f64 / (1024.0 * 1024.0);
                            let pct = ((downloaded as f64 / tot.max(1) as f64) * 100.0).min(100.0);
                            let eta_str = if speed > 0.01 && tot > downloaded {
                                let rem_secs = ((tot - downloaded) as f64 / (1024.0 * 1024.0) / speed) as u64;
                                if rem_secs >= 60 {
                                    format!(" • ~{}m {}s left", rem_secs / 60, rem_secs % 60)
                                } else {
                                    format!(" • ~{rem_secs}s left")
                                }
                            } else {
                                String::new()
                            };
                            self.status_text = format!(
                                "Downloading {mb:.1} / {tot_mb:.1} MB ({pct:.0}%) • {speed:.1} MB/s{eta_str}"
                            );
                        } else {
                            self.status_text = format!("Downloading {mb:.1} MB • {speed:.1} MB/s");
                        }
                    }
                    WorkerMsg::Event(ProgressEvent::Extracting) => {
                        self.download_progress = None;
                        self.download_started = None;
                        self.extracting = true;
                    }
                    WorkerMsg::CheckDone(c) => done_check = Some(c),
                    WorkerMsg::InstallDone(o) => done_install = Some(o),
                    WorkerMsg::ManagerUpdateDone(r) => done_mgr_update = Some(r),
                    WorkerMsg::AgyDone(r) => done_agy = Some(r),
                    WorkerMsg::UninstallDone(r) => done_uninstall = Some(r),
                }
            }
        }

        if let Some(check) = done_check {
            self.rx = None;
            self.last_checked = Local::now().format("Checked %H:%M:%S").to_string();
            match check {
                CheckOutcome::UpToDate => {
                    self.state = AppState::UpToDate;
                    self.pending_update_url = None;
                    self.status_text = "Antigravity is already up to date".to_string();
                }
                CheckOutcome::UpdateAvailable(url) => {
                    self.state = AppState::UpdateAvailable;
                    self.pending_update_url = Some(url.clone());
                    self.status_text =
                        "Update available — click Install Update to download".to_string();
                    self.logs.push(format!("Update available: {url}"));
                }
                CheckOutcome::Failed(err) => {
                    self.state = AppState::Error;
                    self.status_text = format!("Check failed: {err}");
                    self.logs.push(format!("Error: {err}"));
                }
            }
        }

        if let Some(outcome) = done_install {
            self.rx = None;
            self.download_progress = None;
            self.download_started = None;
            self.extracting = false;
            self.pending_update_url = None;
            self.last_checked = Local::now().format("Checked %H:%M:%S").to_string();
            self.refresh_status();

            match outcome {
                InstallOutcome::Installed => {
                    self.state = AppState::UpToDate;
                    self.just_finished_install = true;
                    self.status_text = "Antigravity installed successfully!".to_string();
                    notify::send_notification(
                        "Antigravity Installed",
                        "Antigravity is installed in ~/Antigravity.",
                        false,
                        false,
                    );
                }
                InstallOutcome::Updated => {
                    self.state = AppState::UpToDate;
                    self.just_finished_install = true;
                    self.status_text = "Antigravity updated to the latest version!".to_string();
                    notify::send_notification(
                        "Antigravity Updated",
                        "Antigravity has been updated to the latest version.",
                        false,
                        false,
                    );
                }
                InstallOutcome::AlreadyUpToDate => {
                    self.state = AppState::UpToDate;
                    self.status_text = "Antigravity is already up to date".to_string();
                }
                InstallOutcome::AppRunning => {
                    self.state = AppState::AppRunning;
                    self.status_text =
                        "Antigravity is running — close it or click Force Reinstall".to_string();
                }
                InstallOutcome::Cancelled => {
                    self.state = AppState::Idle;
                    self.status_text = "Download cancelled".to_string();
                    if self.close_after_cancel {
                        self.close_after_cancel = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                InstallOutcome::Failed(err) => {
                    self.state = AppState::Error;
                    self.status_text = format!("Failed: {err}");
                    notify::send_notification("Antigravity Error", &err, true, false);
                }
            }
        }

        if let Some(res) = done_mgr_update {
            self.rx = None;
            self.download_progress = None;
            self.download_started = None;
            self.extracting = false;
            match res {
                Ok(Some(exe_path)) => {
                    self.state = AppState::UpToDate;
                    self.manager_update = None;
                    self.status_text = "Antigravity Manager updated — restarting...".to_string();
                    notify::send_notification(
                        "Antigravity Manager Updated",
                        "Restarting Antigravity Manager...",
                        false,
                        false,
                    );
                    // Release gui.pid BEFORE spawning the updated AppImage so it doesn't block itself
                    self.gui_lock.take();
                    if Command::new(&exe_path).spawn().is_ok() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else {
                        self.updated_manager_exe = Some(exe_path);
                    }
                }
                Ok(None) => {
                    self.state = AppState::UpToDate;
                    self.status_text = format!(
                        "Antigravity Manager v{} is already up to date",
                        env!("CARGO_PKG_VERSION")
                    );
                }
                Err(e) if e == "Cancelled" => {
                    self.state = AppState::Idle;
                    self.status_text = "Manager update cancelled".to_string();
                    if self.close_after_cancel {
                        self.close_after_cancel = false;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
                Err(e) => {
                    self.state = AppState::Error;
                    self.status_text = format!("Manager update failed: {e}");
                    self.logs.push(format!("Error: {e}"));
                }
            }
        }

        if let Some(res) = done_agy {
            self.rx = None;
            self.extracting = false;
            self.refresh_status();
            match res {
                Ok(()) => {
                    self.state = AppState::UpToDate;
                    self.status_text = "agy CLI installed successfully!".to_string();
                }
                Err(e) => {
                    self.state = AppState::Error;
                    self.status_text = format!("agy CLI install failed: {e}");
                    self.logs.push(format!("Error: {e}"));
                }
            }
        }

        if let Some(res) = done_uninstall {
            self.rx = None;
            self.extracting = false;
            self.refresh_status();
            match res {
                Ok(removed_mgr) => {
                    self.state = AppState::Idle;
                    self.status_text = if removed_mgr {
                        "Antigravity & manager uninstalled".to_string()
                    } else {
                        "Antigravity uninstalled (settings in ~/.gemini preserved)".to_string()
                    };
                    notify::send_notification(
                        "Antigravity Uninstalled",
                        "Antigravity has been removed from ~/Antigravity.",
                        false,
                        false,
                    );
                }
                Err(e) => {
                    self.state = AppState::Error;
                    self.status_text = e.clone();
                    self.logs.push(format!("Error: {e}"));
                }
            }
        }
    }
}

fn line_color(line: &str) -> egui::Color32 {
    if line.starts_with("Error:") || line.contains("Failed") {
        egui::Color32::from_rgb(252, 165, 165)
    } else if line.contains("running") || line.starts_with("Note:") {
        egui::Color32::from_rgb(252, 211, 77)
    } else if line.contains("Installed") || line.contains("up to date") || line.contains("complete")
    {
        egui::Color32::from_rgb(110, 231, 183)
    } else {
        egui::Color32::from_rgb(200, 208, 226)
    }
}

impl eframe::App for ManagerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_theme(&ctx);

        // On startup: dry-run check if already installed; install immediately only if --force or source passed
        if !self.auto_started {
            self.auto_started = true;
            if self.initial_force || self.initial_source.is_some() {
                let src = self.initial_source.clone();
                self.start_install_or_update(&ctx, self.initial_force, src);
            } else if self.installed {
                self.start_check_only(&ctx);
            }
        }

        self.poll_worker(&ctx);
        self.poll_live_process_status();
        ctx.request_repaint_after(Duration::from_secs(2));

        // Intercept window X button if an operation is actively running
        if ctx.input(|i| i.viewport().close_requested()) && self.state == AppState::Working {
            self.request_safe_close(&ctx);
        }

        egui::CentralPanel::default()
            .frame(egui::Frame::central_panel(ui.style()).inner_margin(18.0))
            .show(ui, |ui| {
                // Header
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("Antigravity Manager")
                                .size(19.0)
                                .strong()
                                .color(egui::Color32::from_rgb(238, 241, 248)),
                        );
                        let ver_str = match (&self.installed_version, self.installed) {
                            (Some(v), true) => format!("v{v}"),
                            (None, true) => "Installed".to_string(),
                            (_, false) => "Not installed".to_string(),
                        };
                        ui.label(
                            egui::RichText::new(format!(
                                "{ver_str} • {} • {}",
                                self.deps_report.distro.pretty_name, self.last_checked
                            ))
                            .size(11.5)
                            .color(egui::Color32::from_rgb(138, 146, 168)),
                        );
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (badge_text, badge_bg, badge_fg) = match self.state {
                            AppState::Idle => (
                                if self.installed { "READY" } else { "NOT INSTALLED" },
                                egui::Color32::from_rgb(44, 49, 66),
                                egui::Color32::from_rgb(185, 192, 212),
                            ),
                            AppState::Working => (
                                "WORKING",
                                egui::Color32::from_rgb(30, 58, 110),
                                egui::Color32::from_rgb(130, 180, 255),
                            ),
                            AppState::UpToDate => (
                                "UP TO DATE",
                                egui::Color32::from_rgb(22, 74, 52),
                                egui::Color32::from_rgb(110, 231, 183),
                            ),
                            AppState::UpdateAvailable => (
                                "UPDATE AVAILABLE",
                                egui::Color32::from_rgb(30, 58, 110),
                                egui::Color32::from_rgb(147, 197, 253),
                            ),
                            AppState::AppRunning => (
                                "APP OPEN",
                                egui::Color32::from_rgb(92, 62, 20),
                                egui::Color32::from_rgb(252, 211, 77),
                            ),
                            AppState::Error => (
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

                ui.add_space(10.0);

                // Manager updated banner (Restart CTA)
                if let Some(ref new_exe) = self.updated_manager_exe.clone() {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(20, 56, 40))
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgb(34, 197, 94),
                        ))
                        .corner_radius(8.0)
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("Antigravity Manager updated!")
                                        .strong()
                                        .size(12.5)
                                        .color(egui::Color32::from_rgb(134, 239, 172)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let restart_btn = egui::Button::new(
                                            egui::RichText::new("Restart Manager")
                                                .strong()
                                                .color(egui::Color32::WHITE),
                                        )
                                        .fill(egui::Color32::from_rgb(22, 163, 74))
                                        .corner_radius(6.0);
                                        if ui.add(restart_btn).clicked() {
                                            self.gui_lock.take();
                                            let _ = Command::new(new_exe).spawn();
                                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(8.0);
                }

                // New Antigravity Manager release banner (AppImage in-app update vs compiled copy command)
                if let Some(rel) = self.manager_update.clone() {
                    let is_appimage = installer::is_running_as_appimage();
                    let is_busy = self.state == AppState::Working;
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(26, 36, 68))
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgb(66, 108, 245),
                        ))
                        .corner_radius(8.0)
                        .inner_margin(8.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let msg = if is_appimage {
                                    format!("New Antigravity Manager {} is available", rel.tag)
                                } else {
                                    format!(
                                        "New Antigravity Manager {} available (compiled build)",
                                        rel.tag
                                    )
                                };
                                ui.label(
                                    egui::RichText::new(msg)
                                        .size(12.0)
                                        .color(egui::Color32::from_rgb(190, 212, 255)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.hyperlink_to("Releases ↗", &rel.release_url);
                                        if is_appimage {
                                            if rel.appimage_url.is_some() {
                                                let upd_btn = egui::Button::new(
                                                    egui::RichText::new("Update Manager").strong(),
                                                )
                                                .fill(egui::Color32::from_rgb(66, 108, 245))
                                                .corner_radius(5.0);
                                                if ui.add_enabled(!is_busy, upd_btn).clicked() {
                                                    self.start_manager_self_update(
                                                        &ctx,
                                                        Some(rel.clone()),
                                                    );
                                                }
                                            }
                                        } else if ui
                                            .small_button("Copy Update Command")
                                            .clicked()
                                        {
                                            ctx.copy_text(SOURCE_UPDATE_CMD.to_string());
                                            self.logs.push(format!(
                                                "Copied source update command: {SOURCE_UPDATE_CMD}"
                                            ));
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(8.0);
                }

                // Missing distro dependencies warning banner
                if !self.deps_report.missing.is_empty() {
                    egui::Frame::new()
                        .fill(egui::Color32::from_rgb(54, 38, 16))
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            egui::Color32::from_rgb(140, 96, 30),
                        ))
                        .corner_radius(8.0)
                        .inner_margin(10.0)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Missing {} distro dependencies for Antigravity / agy",
                                        self.deps_report.missing.len()
                                    ))
                                    .strong()
                                    .size(12.5)
                                    .color(egui::Color32::from_rgb(252, 211, 77)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if let Some(ref cmd) = self.deps_report.install_command {
                                            if ui.small_button("Copy Install Command").clicked() {
                                                ctx.copy_text(cmd.clone());
                                                self.logs.push(format!(
                                                    "Copied dependency install command: {cmd}"
                                                ));
                                            }
                                        }
                                    },
                                );
                            });
                            for dep in &self.deps_report.missing {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "• {} ({}) — {}",
                                        dep.label, dep.package, dep.reason
                                    ))
                                    .size(11.0)
                                    .color(egui::Color32::from_rgb(235, 215, 175)),
                                );
                            }
                            if let Some(ref cmd) = self.deps_report.install_command {
                                ui.label(
                                    egui::RichText::new(cmd)
                                        .monospace()
                                        .size(11.0)
                                        .color(egui::Color32::from_rgb(253, 230, 138)),
                                );
                            }
                        });
                    ui.add_space(10.0);
                }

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
                            AppState::Working => {
                                if let Some((dl, Some(tot))) = self.download_progress {
                                    ((dl as f32 / tot.max(1) as f32).clamp(0.0, 1.0), false)
                                } else {
                                    let t = (ctx.input(|i| i.time) * 0.65) % 1.0;
                                    (t as f32, true)
                                }
                            }
                            AppState::UpToDate => (1.0, false),
                            _ => (0.0, false),
                        };
                        ui.add(egui::ProgressBar::new(progress_val).animate(animate));
                        if self.state == AppState::Working {
                            ctx.request_repaint();
                        }
                    });

                ui.add_space(8.0);

                // Quick settings & CLI strip
                ui.horizontal(|ui| {
                    let mut autostart = self.autostart_enabled;
                    if ui.checkbox(&mut autostart, "Autostart Tray").changed() {
                        match installer::set_autostart(&self.paths, autostart) {
                            Ok(()) => {
                                self.autostart_enabled = autostart;
                                self.logs.push(if autostart {
                                    "Enabled tray autostart on login.".into()
                                } else {
                                    "Disabled tray autostart.".into()
                                });
                                if autostart
                                    && installer::is_running_as_appimage()
                                    && !self.manager_installed
                                {
                                    self.logs.push(
                                        "Note: Autostart points to this AppImage's current path. Moving or deleting it will break autostart — click 'Integrate AppImage' to install a permanent copy in ~/.local/bin."
                                            .into(),
                                    );
                                }
                            }
                            Err(e) => self.logs.push(format!("Error: {e}")),
                        }
                    }

                    let mut auto_chk = self.auto_check_enabled;
                    if ui.checkbox(&mut auto_chk, "Daily check:").changed() {
                        match installer::write_auto_check(&self.paths, auto_chk) {
                            Ok(()) => {
                                self.auto_check_enabled = auto_chk;
                                self.logs.push(if auto_chk {
                                    format!(
                                        "Enabled daily auto-check at {}.",
                                        installer::format_hour(self.schedule_hour)
                                    )
                                } else {
                                    "Paused daily automatic update checks.".into()
                                });
                            }
                            Err(e) => self.logs.push(format!("Error: {e}")),
                        }
                    }
                    let mut selected_hour = self.schedule_hour;
                    ui.add_enabled_ui(self.auto_check_enabled, |ui| {
                        egui::ComboBox::from_id_salt("daily_schedule_hour")
                            .width(88.0)
                            .selected_text(installer::format_hour(selected_hour))
                            .show_ui(ui, |ui| {
                                for h in 0..24 {
                                    ui.selectable_value(
                                        &mut selected_hour,
                                        h,
                                        installer::format_hour(h),
                                    );
                                }
                            });
                    });
                    if selected_hour != self.schedule_hour {
                        match installer::write_schedule_hour(&self.paths, selected_hour) {
                            Ok(()) => {
                                self.schedule_hour = selected_hour;
                                self.logs.push(format!(
                                    "Daily auto-check time set to {}.",
                                    installer::format_hour(selected_hour)
                                ));
                            }
                            Err(e) => self.logs.push(format!("Error: {e}")),
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let is_busy = self.state == AppState::Working;
                        if ui
                            .add_enabled(
                                !is_busy,
                                egui::Button::new(if self.agy_installed {
                                    "Reinstall agy CLI"
                                } else {
                                    "Install agy CLI"
                                })
                                .corner_radius(6.0),
                            )
                            .clicked()
                        {
                            self.start_agy_install(&ctx);
                        }
                        if self.agy_installed {
                            ui.label(
                                egui::RichText::new("agy CLI ✓")
                                    .size(11.5)
                                    .color(egui::Color32::from_rgb(110, 231, 183)),
                            );
                        }

                        if installer::is_running_as_appimage() && self.updated_manager_exe.is_none()
                        {
                            let mgr_label = match &self.manager_update {
                                Some(rel) => format!("Update Manager ({})", rel.tag),
                                None => "Update Manager".to_string(),
                            };
                            if ui
                                .add_enabled(
                                    !is_busy,
                                    egui::Button::new(mgr_label).corner_radius(6.0),
                                )
                                .clicked()
                            {
                                let known = self.manager_update.clone();
                                self.start_manager_self_update(&ctx, known);
                            }
                        }

                        if !self.manager_installed {
                            let label = if installer::is_running_as_appimage() {
                                "Integrate AppImage"
                            } else {
                                "Install Manager"
                            };
                            if ui
                                .add_enabled(!is_busy, egui::Button::new(label).corner_radius(6.0))
                                .clicked()
                            {
                                match installer::self_install_binary(&self.paths) {
                                    Ok(()) => {
                                        self.manager_installed = true;
                                        self.logs.push(format!(
                                            "Installed manager to {} and registered app menu entry.",
                                            self.paths.manager_bin.display()
                                        ));
                                    }
                                    Err(e) => self.logs.push(format!("Error: {e}")),
                                }
                            }
                        }
                    });
                });

                ui.add_space(6.0);

                // Launch compatibility toggles (Wayland + Ubuntu 24.04+ / AppArmor)
                ui.horizontal(|ui| {
                    let mut wl = self.wayland;
                    if ui
                        .checkbox(&mut wl, "Native Wayland (--ozone-platform-hint=auto)")
                        .changed()
                    {
                        match installer::write_wayland(&self.paths, wl) {
                            Ok(()) => {
                                self.wayland = wl;
                                self.logs.push(if wl {
                                    "Enabled --ozone-platform-hint=auto in antigravity.desktop."
                                        .into()
                                } else {
                                    "Disabled Wayland ozone flag in antigravity.desktop.".into()
                                });
                            }
                            Err(e) => self.logs.push(format!("Error: {e}")),
                        }
                    }

                    let mut no_sb = self.no_sandbox;
                    if ui.checkbox(&mut no_sb, "Use --no-sandbox").changed() {
                        match installer::write_no_sandbox(&self.paths, no_sb) {
                            Ok(()) => {
                                self.no_sandbox = no_sb;
                                self.logs.push(if no_sb {
                                    "Enabled --no-sandbox in antigravity.desktop.".into()
                                } else {
                                    "Disabled --no-sandbox in antigravity.desktop.".into()
                                });
                            }
                            Err(e) => self.logs.push(format!("Error: {e}")),
                        }
                    }
                    if self.apparmor_restricted && !self.no_sandbox {
                        ui.label(
                            egui::RichText::new("(recommended)")
                                .size(11.0)
                                .color(egui::Color32::from_rgb(252, 211, 77)),
                        );
                    }
                });

                ui.add_space(6.0);

                // Collapsible tools & manual tarball / URL fallback
                egui::CollapsingHeader::new("Advanced Tools & Manual Fallback")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let is_busy = self.state == AppState::Working;
                            ui.add(
                                egui::TextEdit::singleline(&mut self.manual_source)
                                    .hint_text("Path to Antigravity.tar.gz or https://...")
                                    .desired_width(ui.available_width() - 135.0),
                            );
                            let can_run = !is_busy && !self.manual_source.trim().is_empty();
                            if ui
                                .add_enabled(
                                    can_run,
                                    egui::Button::new("Install Source").corner_radius(6.0),
                                )
                                .clicked()
                            {
                                let src = self.manual_source.trim().to_string();
                                self.start_install_or_update(&ctx, true, Some(src));
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    self.paths.install_dir.exists(),
                                    egui::Button::new("Open ~/Antigravity").corner_radius(6.0),
                                )
                                .clicked()
                            {
                                let _ = Command::new("xdg-open")
                                    .arg(&self.paths.install_dir)
                                    .spawn();
                            }
                            if ui
                                .add_enabled(
                                    self.paths.log_file.is_file(),
                                    egui::Button::new("Open Tray Log").corner_radius(6.0),
                                )
                                .clicked()
                            {
                                let _ = Command::new("xdg-open").arg(&self.paths.log_file).spawn();
                            }
                            if ui
                                .add_enabled(
                                    self.installed && self.state != AppState::Working,
                                    egui::Button::new("Repair Shortcuts & Icon").corner_radius(6.0),
                                )
                                .clicked()
                            {
                                match installer::repair_integration(&self.paths) {
                                    Ok(()) => {
                                        self.logs.push(
                                            "Repaired desktop entry, symlink, antigravity:// handler, and hicolor icon."
                                                .to_string(),
                                        );
                                        self.status_text =
                                            "Repaired shortcuts & icon successfully".to_string();
                                    }
                                    Err(e) => self.logs.push(format!("Error: {e}")),
                                }
                            }
                            if ui
                                .add(egui::Button::new("Copy Diagnostics").corner_radius(6.0))
                                .clicked()
                            {
                                let diag = self.format_diagnostics();
                                ctx.copy_text(diag);
                                self.logs
                                    .push("Copied system diagnostics to clipboard.".to_string());
                            }
                        });
                    });

                ui.add_space(8.0);

                // Live log output card
                let avail_height = (ui.available_height() - 48.0).max(100.0);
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
                                        egui::RichText::new("Ready.")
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
                    let is_busy = self.state == AppState::Working;
                    let primary_label = if !self.installed {
                        "Install Antigravity"
                    } else if self.state == AppState::UpdateAvailable {
                        "Install Update"
                    } else {
                        "Check for Updates"
                    };

                    let primary_btn =
                        egui::Button::new(egui::RichText::new(primary_label).strong())
                            .fill(egui::Color32::from_rgb(66, 108, 245))
                            .corner_radius(6.0);
                    if ui.add_enabled(!is_busy, primary_btn).clicked() {
                        if !self.installed {
                            self.start_install_or_update(&ctx, false, None);
                        } else if self.state == AppState::UpdateAvailable {
                            let url = self.pending_update_url.clone();
                            self.start_install_or_update(&ctx, false, url);
                        } else {
                            self.start_check_only(&ctx);
                        }
                    }

                    if is_busy {
                        let cancel_btn = egui::Button::new(
                            egui::RichText::new("Cancel")
                                .strong()
                                .color(egui::Color32::from_rgb(252, 165, 165)),
                        )
                        .corner_radius(6.0);
                        if ui.add(cancel_btn).clicked() {
                            self.cancel_flag.store(true, Ordering::SeqCst);
                            self.status_text = "Cancelling download...".to_string();
                        }
                    }

                    if self.installed {
                        let launch_btn = if self.app_running {
                            egui::Button::new("Running ✓").corner_radius(6.0)
                        } else if self.just_finished_install {
                            egui::Button::new(
                                egui::RichText::new("Launch Antigravity")
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(22, 163, 74))
                            .corner_radius(6.0)
                        } else {
                            egui::Button::new("Launch").corner_radius(6.0)
                        };
                        if ui
                            .add_enabled(!is_busy && !self.app_running, launch_btn)
                            .clicked()
                        {
                            match installer::launch_antigravity(&self.paths) {
                                Ok(()) => {
                                    self.app_running = true;
                                    self.logs.push("Launched Antigravity.".to_string());
                                }
                                Err(e) => self.logs.push(format!("Note: {e}")),
                            }
                        }

                        if self.app_running {
                            let close_upd_btn = egui::Button::new(
                                egui::RichText::new("Close & Update")
                                    .color(egui::Color32::from_rgb(252, 211, 77)),
                            )
                            .corner_radius(6.0);
                            if ui.add_enabled(!is_busy, close_upd_btn).clicked() {
                                self.start_close_and_update(&ctx);
                            }
                        }

                        let force_btn = egui::Button::new("Force Reinstall").corner_radius(6.0);
                        if ui.add_enabled(!is_busy, force_btn).clicked() {
                            self.start_install_or_update(&ctx, true, None);
                        }

                        let uninstall_btn = egui::Button::new(
                            egui::RichText::new("Uninstall…")
                                .color(egui::Color32::from_rgb(252, 165, 165)),
                        )
                        .corner_radius(6.0);
                        if ui.add_enabled(!is_busy, uninstall_btn).clicked() {
                            self.uninstall_remove_manager = false;
                            self.show_uninstall_modal = true;
                        }
                    }

                    let tray_label = if self.tray_running {
                        "Tray Running ✓"
                    } else {
                        "Start Tray"
                    };
                    let tray_btn = egui::Button::new(tray_label).corner_radius(6.0);
                    if ui.add_enabled(!self.tray_running, tray_btn).clicked() {
                        let exe = installer::persistent_manager_exe(&self.paths);
                        if Command::new(exe).arg("--tray").spawn().is_ok() {
                            self.tray_running = true;
                            self.logs
                                .push("Started system tray icon in background.".to_string());
                        }
                    }

                    let copy_btn = egui::Button::new("Copy Logs").corner_radius(6.0);
                    if ui.add_enabled(!self.logs.is_empty(), copy_btn).clicked() {
                        ctx.copy_text(self.logs.join("\n"));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new("Close").corner_radius(6.0)).clicked() {
                            self.request_safe_close(&ctx);
                        }
                    });
                });
            });

        // Uninstall confirmation modal
        if self.show_uninstall_modal {
            let app_running = installer::is_antigravity_running(&self.paths.install_dir);
            egui::Window::new("Confirm Uninstall")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(&ctx, |ui| {
                    ui.set_min_width(390.0);
                    ui.label("The following paths will be removed:");
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "• {}\n• {}\n• {}",
                            self.paths.install_dir.display(),
                            self.paths.app_symlink.display(),
                            self.paths.desktop_file.display()
                        ))
                        .monospace()
                        .size(11.5),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new("Your settings and login in ~/.gemini will be kept.")
                            .size(11.5)
                            .color(egui::Color32::from_rgb(138, 146, 168)),
                    );
                    ui.add_space(8.0);
                    ui.checkbox(
                        &mut self.uninstall_remove_manager,
                        "Also remove tray autostart & manager binaries",
                    );

                    if app_running {
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new(
                                "Antigravity is currently running. Close it first to uninstall.",
                            )
                            .color(egui::Color32::from_rgb(252, 211, 77)),
                        );
                    }

                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if ui.button("Cancel").clicked() {
                            self.show_uninstall_modal = false;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let confirm_btn = egui::Button::new(
                                egui::RichText::new("Uninstall")
                                    .strong()
                                    .color(egui::Color32::WHITE),
                            )
                            .fill(egui::Color32::from_rgb(185, 45, 55));
                            if ui.add_enabled(!app_running, confirm_btn).clicked() {
                                let rm_mgr = self.uninstall_remove_manager;
                                self.show_uninstall_modal = false;
                                self.start_uninstall(&ctx, rm_mgr);
                            }
                        });
                    });
                });
        }
    }
}

fn print_help() {
    println!(
        "antigravity-manager — Pure-Rust installer, updater & tray daemon for Google Antigravity\n\
         \n\
         Usage:\n\
           antigravity-manager                     Launch the GUI installer/updater\n\
           antigravity-manager --tray              Run background system tray (12:00 AM auto-check)\n\
           antigravity-manager --update [--force]  Run headless CLI install/update\n\
           antigravity-manager --install-agy       Install the agy CLI\n\
           antigravity-manager --install-manager   Install AppImage/binary into ~/.local/bin & app menu\n\
           antigravity-manager --update-manager    Update the running AppImage internally from GitHub Releases\n\
           antigravity-manager --uninstall [--remove-manager]\n\
           antigravity-manager --enable-tray       Enable XDG autostart & remove legacy systemd timer\n\
           antigravity-manager --disable-tray      Disable XDG autostart & remove legacy systemd timer\n\
           antigravity-manager --check-deps        Check native Linux distro dependencies\n\
           antigravity-manager --status            Print full manager, Antigravity, tray & dependency status\n\
           antigravity-manager --repair            Repair desktop entry, symlink, icon & antigravity:// handler\n\
           antigravity-manager [TARBALL_OR_URL]    Install/update from a local .tar.gz or URL"
    );
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    let paths = Paths::resolve();

    if args.iter().any(|a| a == "-h" || a == "--help") {
        print_help();
        return Ok(());
    }

    if args.iter().any(|a| a == "--tray") {
        tray::run_tray(paths);
        return Ok(());
    }

    if args.iter().any(|a| a == "--status") {
        let report = deps::check_dependencies();
        println!("{}", installer::format_status_summary(&paths, &report));
        return Ok(());
    }

    if args.iter().any(|a| a == "--repair") {
        match installer::repair_integration(&paths) {
            Ok(()) => {
                println!(
                    "Repaired desktop entry, symlink, antigravity:// handler, and hicolor icon."
                );
                return Ok(());
            }
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--check-deps") {
        let report = deps::check_dependencies();
        println!("Distro: {}", report.distro.pretty_name);
        println!(
            "glibc:  {}",
            report
                .glibc_version
                .as_deref()
                .unwrap_or("not detected (non-glibc / musl?)")
        );
        if report.missing.is_empty() {
            println!("All required native dependencies are installed.");
        } else {
            println!("Missing dependencies:");
            for d in &report.missing {
                println!("  - {} ({}) — {}", d.label, d.package, d.reason);
            }
            if let Some(cmd) = report.install_command {
                println!("\nInstall with:\n  {cmd}");
            }
        }
        return Ok(());
    }

    if args.iter().any(|a| a == "--enable-tray") {
        if let Err(e) = installer::set_autostart(&paths, true) {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
        println!("Enabled tray autostart: {}", paths.autostart_file.display());
        return Ok(());
    }

    if args.iter().any(|a| a == "--disable-tray") {
        if let Err(e) = installer::set_autostart(&paths, false) {
            eprintln!("Error: {e}");
            std::process::exit(1);
        }
        println!("Disabled tray autostart and cleaned up legacy systemd timer.");
        return Ok(());
    }

    if args.iter().any(|a| a == "--install-manager") {
        match installer::self_install_binary(&paths) {
            Ok(()) => {
                println!("Installed manager to {}", paths.manager_bin.display());
                return Ok(());
            }
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--update-manager") {
        if !installer::is_running_as_appimage() {
            eprintln!("Not running as an AppImage. Update compiled builds with:\n  {SOURCE_UPDATE_CMD}");
            std::process::exit(1);
        }
        match installer::check_latest_manager_release() {
            Some(rel) => match rel.appimage_url {
                Some(url) => match installer::self_update_appimage(
                    &paths,
                    &url,
                    rel.checksum_url.as_deref(),
                    true,
                    None,
                    |ev| {
                        if let ProgressEvent::Log(l) = ev {
                            println!("{l}");
                        }
                    },
                ) {
                    Ok(p) => {
                        println!("Updated Antigravity Manager AppImage to {} at {}", rel.tag, p.display());
                        return Ok(());
                    }
                    Err(e) => {
                        eprintln!("Error: {e}");
                        std::process::exit(1);
                    }
                },
                None => {
                    eprintln!("Release {} does not have an AppImage asset yet.", rel.tag);
                    std::process::exit(1);
                }
            },
            None => {
                println!("Antigravity Manager v{} is already up to date.", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
        }
    }

    if args.iter().any(|a| a == "--install-agy") {
        match installer::install_agy_cli(|ev| {
            if let ProgressEvent::Log(l) = ev {
                println!("{l}");
            }
        }) {
            Ok(()) => return Ok(()),
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--uninstall") {
        let remove_mgr = args.iter().any(|a| a == "--remove-manager");
        match installer::uninstall_antigravity(&paths, remove_mgr, |ev| {
            if let ProgressEvent::Log(l) = ev {
                println!("{l}");
            }
        }) {
            Ok(()) => return Ok(()),
            Err(e) => {
                eprintln!("Error: {e}");
                std::process::exit(1);
            }
        }
    }

    let force = args.iter().any(|a| a == "-f" || a == "--force");
    let source = args.iter().find(|a| !a.starts_with('-')).cloned();
    let cli_mode = args
        .iter()
        .any(|a| a == "--update" || a == "--install" || a == "--cli");

    if cli_mode {
        let outcome = installer::install_or_update(&paths, force, source.as_deref(), None, |ev| {
            if let ProgressEvent::Log(l) = ev {
                println!("{l}");
            }
        });
        match outcome {
            InstallOutcome::Installed
            | InstallOutcome::Updated
            | InstallOutcome::AlreadyUpToDate => return Ok(()),
            InstallOutcome::AppRunning | InstallOutcome::Cancelled | InstallOutcome::Failed(_) => {
                std::process::exit(1)
            }
        }
    }

    // Single-instance GUI lock (blocks opening a second GUI window)
    let Some(gui_lock) = installer::acquire_gui_lock(&paths) else {
        notify::send_notification(
            "Antigravity Manager",
            "Antigravity Manager is already open.",
            false,
            false,
        );
        return Ok(());
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([640.0, 460.0])
            .with_min_inner_size([520.0, 360.0]),
        ..Default::default()
    };

    eframe::run_native(
        "Antigravity Manager",
        options,
        Box::new(move |_cc| Ok(Box::new(ManagerApp::new(gui_lock, force, source)))),
    )
}
