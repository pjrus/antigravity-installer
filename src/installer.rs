use flate2::read::GzDecoder;
use regex::Regex;
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tar::Archive;

const DOWNLOAD_PAGE: &str = "https://antigravity.google/download";
const AGY_CLI_INSTALL_URL: &str = "https://antigravity.google/cli/install.sh";
const MANAGER_ICON_SVG: &str = include_str!("../packaging/antigravity-manager.svg");
const ANTIGRAVITY_FALLBACK_ICON_SVG: &str = include_str!("../packaging/antigravity.svg");

#[derive(Clone, Debug)]
pub struct Paths {
    pub home: PathBuf,
    pub install_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub app_dir: PathBuf,
    pub autostart_dir: PathBuf,
    pub manager_bin: PathBuf,
    pub manager_appimage: PathBuf,
    pub update_symlink: PathBuf,
    pub app_symlink: PathBuf,
    pub desktop_file: PathBuf,
    pub app_icon_png: PathBuf,
    pub app_icon_svg: PathBuf,
    pub manager_desktop_file: PathBuf,
    pub manager_icon_file: PathBuf,
    pub autostart_file: PathBuf,
    pub schedule_config_file: PathBuf,
    pub meta_file: PathBuf,
    pub state_file: PathBuf,
    pub log_file: PathBuf,
    pub tray_pid_file: PathBuf,
    pub gui_pid_file: PathBuf,
    pub op_lock_file: PathBuf,
}

impl Paths {
    pub fn resolve() -> Self {
        let home = PathBuf::from(env::var("HOME").unwrap_or_else(|_| ".".to_string()));
        let install_dir = env::var("ANTIGRAVITY_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join("Antigravity"));
        let bin_dir = home.join(".local/bin");
        let app_dir = home.join(".local/share/applications");
        let autostart_dir = home.join(".config/autostart");
        Self {
            manager_bin: bin_dir.join("antigravity-manager"),
            manager_appimage: home.join("Applications/AntigravityManager.AppImage"),
            update_symlink: bin_dir.join("antigravity-update"),
            app_symlink: bin_dir.join("antigravity"),
            desktop_file: app_dir.join("antigravity.desktop"),
            app_icon_png: home.join(".local/share/icons/hicolor/256x256/apps/antigravity.png"),
            app_icon_svg: home.join(".local/share/icons/hicolor/scalable/apps/antigravity.svg"),
            manager_desktop_file: app_dir.join("antigravity-manager.desktop"),
            manager_icon_file: home
                .join(".local/share/icons/hicolor/scalable/apps/antigravity-manager.svg"),
            autostart_file: autostart_dir.join("antigravity-updater-tray.desktop"),
            schedule_config_file: home.join(".config/antigravity-manager/schedule.conf"),
            meta_file: install_dir.join(".install-meta"),
            state_file: home.join(".local/state/antigravity-updater/last-auto-check"),
            log_file: home.join(".local/state/antigravity-updater/updater.log"),
            tray_pid_file: home.join(".local/state/antigravity-updater/tray.pid"),
            gui_pid_file: home.join(".local/state/antigravity-updater/gui.pid"),
            op_lock_file: home.join(".local/state/antigravity-updater/op.lock"),
            home,
            install_dir,
            bin_dir,
            app_dir,
            autostart_dir,
        }
    }
}

#[derive(Clone, Debug)]
pub enum ProgressEvent {
    Log(String),
    Status(String),
    Download { downloaded: u64, total: Option<u64> },
    Extracting,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InstallOutcome {
    Installed,
    Updated,
    AlreadyUpToDate,
    AppRunning,
    Cancelled,
    Failed(String),
}

pub fn append_tray_log(paths: &Paths, line: &str) {
    if let Some(parent) = paths.log_file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let mut lines: Vec<String> = fs::read_to_string(&paths.log_file)
        .unwrap_or_default()
        .lines()
        .map(String::from)
        .collect();
    lines.push(format!("[{stamp}] {line}"));
    if lines.len() > 200 {
        let excess = lines.len() - 200;
        lines.drain(0..excess);
    }
    let _ = fs::write(&paths.log_file, lines.join("\n") + "\n");
}

pub fn read_schedule_hour(paths: &Paths) -> u32 {
    let Ok(text) = fs::read_to_string(&paths.schedule_config_file) else {
        return 0;
    };
    for line in text.lines() {
        if let Some(val) = line.trim().strip_prefix("hour=") {
            if let Ok(h) = val.trim().parse::<u32>() {
                if h <= 23 {
                    return h;
                }
            }
        }
    }
    0
}

pub fn is_apparmor_userns_restricted() -> bool {
    fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
        .map(|s| s.trim() == "1")
        .unwrap_or(false)
}

pub fn read_no_sandbox(paths: &Paths) -> bool {
    read_bool_setting(paths, "no_sandbox=")
}

pub fn read_wayland(paths: &Paths) -> bool {
    read_bool_setting(paths, "wayland=")
}

fn read_bool_setting(paths: &Paths, prefix: &str) -> bool {
    let Ok(text) = fs::read_to_string(&paths.schedule_config_file) else {
        return false;
    };
    for line in text.lines() {
        if let Some(val) = line.trim().strip_prefix(prefix) {
            return matches!(val.trim(), "true" | "1" | "yes");
        }
    }
    false
}

pub fn read_auto_check(paths: &Paths) -> bool {
    let Ok(text) = fs::read_to_string(&paths.schedule_config_file) else {
        return true;
    };
    for line in text.lines() {
        if let Some(val) = line.trim().strip_prefix("auto_check=") {
            return matches!(val.trim(), "true" | "1" | "yes");
        }
    }
    true
}

pub fn write_schedule_hour(paths: &Paths, hour: u32) -> Result<(), String> {
    write_manager_config(
        paths,
        hour.min(23),
        read_auto_check(paths),
        read_no_sandbox(paths),
        read_wayland(paths),
    )
}

pub fn write_auto_check(paths: &Paths, auto_check: bool) -> Result<(), String> {
    write_manager_config(
        paths,
        read_schedule_hour(paths),
        auto_check,
        read_no_sandbox(paths),
        read_wayland(paths),
    )
}

pub fn write_no_sandbox(paths: &Paths, no_sandbox: bool) -> Result<(), String> {
    write_manager_config(
        paths,
        read_schedule_hour(paths),
        read_auto_check(paths),
        no_sandbox,
        read_wayland(paths),
    )?;
    if let Some(binary_path) = find_binary(&paths.install_dir) {
        write_desktop_entry(paths, &binary_path)?;
    }
    Ok(())
}

pub fn write_wayland(paths: &Paths, wayland: bool) -> Result<(), String> {
    write_manager_config(
        paths,
        read_schedule_hour(paths),
        read_auto_check(paths),
        read_no_sandbox(paths),
        wayland,
    )?;
    if let Some(binary_path) = find_binary(&paths.install_dir) {
        write_desktop_entry(paths, &binary_path)?;
    }
    Ok(())
}

fn write_manager_config(
    paths: &Paths,
    hour: u32,
    auto_check: bool,
    no_sandbox: bool,
    wayland: bool,
) -> Result<(), String> {
    if let Some(parent) = paths.schedule_config_file.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create config dir failed: {e}"))?;
    }
    fs::write(
        &paths.schedule_config_file,
        format!("hour={hour}\nauto_check={auto_check}\nno_sandbox={no_sandbox}\nwayland={wayland}\n"),
    )
    .map_err(|e| format!("write schedule.conf failed: {e}"))
}

pub fn format_hour(hour: u32) -> String {
    match hour % 24 {
        0 => "12:00 AM".to_string(),
        1..=11 => format!("{hour}:00 AM"),
        12 => "12:00 PM".to_string(),
        h => format!("{}:00 PM", h - 12),
    }
}

pub fn detect_arch() -> Result<&'static str, String> {
    match env::consts::ARCH {
        "x86_64" => Ok("linux-x64"),
        "aarch64" => Ok("linux-arm64"),
        other => Err(format!("Unsupported architecture: {other}")),
    }
}

/// Pure-Rust /proc scan to collect PIDs running from ~/Antigravity.
fn find_antigravity_pids(install_dir: &Path) -> Vec<String> {
    let prefix = format!("{}/", install_dir.display());
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut pids = Vec::new();

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let pid_path = entry.path();
        let matched_exe = fs::read_link(pid_path.join("exe"))
            .map(|exe| exe.to_string_lossy().starts_with(&prefix))
            .unwrap_or(false);
        let matched_cmd = if matched_exe {
            true
        } else {
            fs::read(pid_path.join("cmdline"))
                .map(|b| String::from_utf8_lossy(&b).contains(&prefix))
                .unwrap_or(false)
        };
        if matched_exe || matched_cmd {
            pids.push(name_str.to_string());
        }
    }
    pids
}

/// Pure-Rust /proc scan to check if any process is running from ~/Antigravity.
pub fn is_antigravity_running(install_dir: &Path) -> bool {
    !find_antigravity_pids(install_dir).is_empty()
}

/// Sends SIGTERM to all Antigravity processes and waits up to `timeout_secs` for clean exit.
pub fn close_antigravity_gracefully(install_dir: &Path, timeout_secs: u64) -> Result<(), String> {
    let pids = find_antigravity_pids(install_dir);
    if pids.is_empty() {
        return Ok(());
    }
    for pid in &pids {
        let _ = Command::new("kill").args(["-TERM", pid]).output();
    }
    let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs);
    while std::time::Instant::now() < deadline {
        if !is_antigravity_running(install_dir) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(format!(
        "Antigravity did not close within {timeout_secs}s. Close it manually or use Force Reinstall."
    ))
}

pub fn read_installed_version(install_dir: &Path) -> Option<String> {
    let pkg_json = install_dir.join("resources/app/package.json");
    let text = fs::read_to_string(pkg_json).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("\"version\":") {
            let ver = rest.trim().trim_matches(|c| c == '"' || c == ',');
            if !ver.is_empty() {
                return Some(ver.to_string());
            }
        }
    }
    None
}

/// RAII lockfile holding the current process PID. Removed automatically on Drop.
pub struct PidLockGuard {
    path: PathBuf,
}

impl Drop for PidLockGuard {
    fn drop(&mut self) {
        if let Ok(content) = fs::read_to_string(&self.path) {
            if content.trim() == std::process::id().to_string() {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

fn read_pid_cmdline(pid: &str) -> Option<String> {
    if pid.is_empty() || !pid.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let bytes = fs::read(PathBuf::from("/proc").join(pid).join("cmdline")).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn active_pid_matching(pid_file: &Path, predicate: impl Fn(&str) -> bool) -> Option<String> {
    let pid_str = fs::read_to_string(pid_file).ok()?;
    let pid = pid_str.trim().to_string();
    if let Some(cmd) = read_pid_cmdline(&pid) {
        if predicate(&cmd) {
            return Some(pid);
        }
    }
    // Stale lockfile from crashed/rebooted process — clean it up automatically
    let _ = fs::remove_file(pid_file);
    None
}

fn is_manager_cmdline(cmd: &str) -> bool {
    let lower = cmd.to_lowercase();
    lower.contains("antigravity")
}

pub fn is_tray_running(paths: &Paths) -> bool {
    active_pid_matching(&paths.tray_pid_file, |cmd| {
        is_manager_cmdline(cmd) && cmd.contains("--tray")
    })
    .is_some()
}

pub fn is_gui_running(paths: &Paths) -> bool {
    active_pid_matching(&paths.gui_pid_file, |cmd| {
        is_manager_cmdline(cmd) && !cmd.contains("--tray")
    })
    .is_some()
}

pub fn acquire_gui_lock(paths: &Paths) -> Option<PidLockGuard> {
    if is_gui_running(paths) {
        return None;
    }
    if let Some(parent) = paths.gui_pid_file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&paths.gui_pid_file, std::process::id().to_string());
    Some(PidLockGuard {
        path: paths.gui_pid_file.clone(),
    })
}

pub fn acquire_op_lock(paths: &Paths) -> Result<PidLockGuard, String> {
    if active_pid_matching(&paths.op_lock_file, is_manager_cmdline).is_some() {
        return Err("Another Antigravity Manager operation is already in progress.".to_string());
    }
    if let Some(parent) = paths.op_lock_file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    fs::write(&paths.op_lock_file, std::process::id().to_string())
        .map_err(|e| format!("Failed to acquire operation lock: {e}"))?;
    Ok(PidLockGuard {
        path: paths.op_lock_file.clone(),
    })
}

pub fn stop_tray_by_pid(paths: &Paths) -> bool {
    if let Some(pid) = active_pid_matching(&paths.tray_pid_file, |cmd| {
        is_manager_cmdline(cmd) && cmd.contains("--tray")
    }) {
        let _ = Command::new("kill").arg(&pid).output();
        let _ = fs::remove_file(&paths.tray_pid_file);
        return true;
    }
    false
}

#[derive(Clone, Debug)]
pub struct ManagerRelease {
    pub tag: String,
    pub release_url: String,
    pub appimage_url: Option<String>,
    pub checksum_url: Option<String>,
}

pub fn check_latest_manager_release() -> Option<ManagerRelease> {
    let client = Client::builder()
        .timeout(Duration::from_secs(6))
        .connect_timeout(Duration::from_secs(4))
        .user_agent("antigravity-manager/0.3")
        .build()
        .ok()?;
    let body = client
        .get("https://api.github.com/repos/pjrus/antigravity-installer/releases/latest")
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .ok()?;

    let re = Regex::new(r#""tag_name"\s*:\s*"v?([0-9]+\.[0-9]+\.[0-9]+)""#).ok()?;
    let latest = re.captures(&body)?.get(1)?.as_str().to_string();
    let current = env!("CARGO_PKG_VERSION");

    if parse_semver(&latest) > parse_semver(current) {
        let release_url =
            format!("https://github.com/pjrus/antigravity-installer/releases/tag/v{latest}");
        let asset_re =
            Regex::new(r#""browser_download_url"\s*:\s*"(https://[^"]+\.AppImage)""#).ok();
        let appimage_url = asset_re
            .and_then(|r| r.captures(&body))
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string());
        let sum_re =
            Regex::new(r#""browser_download_url"\s*:\s*"(https://[^"]+SHA256SUMS\.txt)""#).ok();
        let checksum_url = sum_re
            .and_then(|r| r.captures(&body))
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string());
        Some(ManagerRelease {
            tag: format!("v{latest}"),
            release_url,
            appimage_url,
            checksum_url,
        })
    } else {
        None
    }
}

fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("Failed to open file for checksum: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed reading file for checksum: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn verify_appimage_checksum(
    client: &Client,
    checksum_url: &str,
    file_path: &Path,
) -> Result<(), String> {
    let sums = client
        .get(checksum_url)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .map_err(|e| format!("Failed to download SHA256SUMS.txt: {e}"))?;

    let expected = sums
        .lines()
        .find(|l| l.contains(".AppImage"))
        .and_then(|l| l.split_whitespace().next())
        .map(|s| s.to_lowercase())
        .ok_or_else(|| "SHA256SUMS.txt did not contain an AppImage entry.".to_string())?;

    let actual = sha256_file_hex(file_path)?;
    if actual != expected {
        return Err(format!(
            "SHA-256 checksum mismatch! Expected {expected}, got {actual}."
        ));
    }
    Ok(())
}

pub fn self_update_appimage<F>(
    paths: &Paths,
    download_url: &str,
    checksum_url: Option<&str>,
    restart_other_tray: bool,
    cancel: Option<&AtomicBool>,
    mut on_event: F,
) -> Result<PathBuf, String>
where
    F: FnMut(ProgressEvent),
{
    let _op_lock = acquire_op_lock(paths)?;

    let appimage_str = env::var("APPIMAGE")
        .ok()
        .filter(|v| !v.is_empty())
        .ok_or_else(|| "Not running from an AppImage.".to_string())?;
    let appimage_path =
        fs::canonicalize(&appimage_str).unwrap_or_else(|_| PathBuf::from(appimage_str));
    let parent = appimage_path
        .parent()
        .ok_or_else(|| "Invalid AppImage path.".to_string())?;

    let tmp_path = parent.join(format!(
        ".antigravity-manager-update-{}.AppImage",
        std::process::id()
    ));
    let client = build_http_client()?;

    on_event(ProgressEvent::Status(
        "Downloading Antigravity Manager AppImage...".into(),
    ));
    on_event(ProgressEvent::Log(format!("Downloading: {download_url}")));

    match download_file(&client, download_url, &tmp_path, cancel, &mut on_event) {
        Ok(true) => {}
        Ok(false) => {
            let _ = fs::remove_file(&tmp_path);
            return Err("Cancelled".into());
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    }

    if let Some(sum_url) = checksum_url {
        on_event(ProgressEvent::Status("Verifying SHA-256 checksum...".into()));
        on_event(ProgressEvent::Log(format!("Verifying checksum: {sum_url}")));
        if let Err(e) = verify_appimage_checksum(&client, sum_url, &tmp_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
        on_event(ProgressEvent::Log("SHA-256 checksum verified ✓".into()));
    }

    let mut perms = fs::metadata(&tmp_path)
        .map_err(|e| format!("Failed to read downloaded AppImage metadata: {e}"))?
        .permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&tmp_path, perms)
        .map_err(|e| format!("Failed to chmod downloaded AppImage: {e}"))?;

    fs::rename(&tmp_path, &appimage_path)
        .map_err(|e| format!("Failed to replace {}: {e}", appimage_path.display()))?;
    on_event(ProgressEvent::Log(format!(
        "Updated AppImage at {}",
        appimage_path.display()
    )));

    // Keep integrated copy in ~/Applications/AntigravityManager.AppImage in sync if present
    if paths.manager_appimage.is_file() {
        let integrated = fs::canonicalize(&paths.manager_appimage)
            .unwrap_or_else(|_| paths.manager_appimage.clone());
        if integrated != appimage_path {
            let tmp_int = paths.manager_appimage.with_file_name(format!(
                ".AntigravityManager-int-{}.AppImage",
                std::process::id()
            ));
            if fs::copy(&appimage_path, &tmp_int).is_ok() {
                if let Ok(meta) = fs::metadata(&tmp_int) {
                    let mut p = meta.permissions();
                    p.set_mode(0o755);
                    let _ = fs::set_permissions(&tmp_int, p);
                }
                let _ = fs::rename(&tmp_int, &paths.manager_appimage);
            }
        }
    }

    // Restart background tray daemon if requested and running (skip when called from inside tray itself)
    if restart_other_tray && stop_tray_by_pid(paths) {
        let _ = Command::new(&appimage_path).arg("--tray").spawn();
        on_event(ProgressEvent::Log(
            "Restarted background tray daemon with updated AppImage.".into(),
        ));
    }

    Ok(appimage_path)
}

fn parse_semver(v: &str) -> (u32, u32, u32) {
    let mut parts = v.trim_start_matches('v').split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

pub fn is_installed(paths: &Paths) -> bool {
    find_binary(&paths.install_dir).is_some()
}

pub fn is_autostart_enabled(paths: &Paths) -> bool {
    paths.autostart_file.is_file()
}

pub fn is_agy_cli_installed(paths: &Paths) -> bool {
    crate::deps::command_exists("agy") || paths.bin_dir.join("agy").is_file()
}

pub fn is_running_as_appimage() -> bool {
    env::var("APPIMAGE").map(|v| !v.is_empty()).unwrap_or(false)
}

/// True when an external AppImage integrator (e.g. Gear Lever, AppImageLauncher)
/// already integrated this AppImage and created its own .desktop entry.
pub fn is_externally_integrated(paths: &Paths) -> bool {
    if env::var("DESKTOPINTEGRATION")
        .map(|v| !v.is_empty() && v != "0")
        .unwrap_or(false)
    {
        return true;
    }
    if let Ok(entries) = fs::read_dir(&paths.app_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p == paths.manager_desktop_file || p.extension().and_then(|e| e.to_str()) != Some("desktop") {
                continue;
            }
            if let Ok(content) = fs::read_to_string(&p) {
                if content.contains("X-AppImage-Name=Antigravity Manager")
                    || (content.contains("Name=Antigravity Manager") && content.to_lowercase().contains(".appimage"))
                {
                    return true;
                }
            }
        }
    }
    false
}

pub fn is_manager_installed(paths: &Paths) -> bool {
    if is_externally_integrated(paths) {
        return true;
    }
    if is_running_as_appimage() {
        paths.manager_appimage.is_file() && paths.manager_bin.is_file()
    } else {
        paths.manager_bin.is_file()
    }
}

pub fn persistent_manager_exe(paths: &Paths) -> PathBuf {
    if let Ok(appimage) = env::var("APPIMAGE") {
        if !appimage.is_empty() {
            let current = fs::canonicalize(&appimage).unwrap_or_else(|_| PathBuf::from(&appimage));
            if paths.manager_appimage.is_file() {
                if let Ok(integrated) = fs::canonicalize(&paths.manager_appimage) {
                    if integrated == current {
                        return paths.manager_appimage.clone();
                    }
                }
            }
            // Running a portable AppImage: always prefer it over any old ~/.local/bin binary
            return PathBuf::from(appimage);
        }
    }
    if paths.manager_bin.exists() || paths.manager_bin.symlink_metadata().is_ok() {
        return paths.manager_bin.clone();
    }
    env::current_exe().unwrap_or_else(|_| paths.manager_bin.clone())
}

pub fn self_install_binary(paths: &Paths) -> Result<(), String> {
    fs::create_dir_all(&paths.bin_dir).map_err(|e| format!("create bin dir failed: {e}"))?;

    if let Ok(appimage) = env::var("APPIMAGE") {
        if !appimage.is_empty() {
            let src = fs::canonicalize(&appimage).unwrap_or_else(|_| PathBuf::from(&appimage));
            if let Some(parent) = paths.manager_appimage.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create ~/Applications failed: {e}"))?;
            }
            let dst_canon = fs::canonicalize(&paths.manager_appimage).ok();
            if dst_canon.as_ref() != Some(&src) {
                let tmp = paths
                    .manager_appimage
                    .with_file_name(".AntigravityManager.AppImage.tmp");
                fs::copy(&src, &tmp).map_err(|e| format!("copy AppImage failed: {e}"))?;
                let mut perms = fs::metadata(&tmp)
                    .map_err(|e| format!("metadata failed: {e}"))?
                    .permissions();
                perms.set_mode(0o755);
                fs::set_permissions(&tmp, perms).map_err(|e| format!("chmod failed: {e}"))?;
                fs::rename(&tmp, &paths.manager_appimage)
                    .map_err(|e| format!("rename AppImage failed: {e}"))?;
            }

            // Clean up any legacy AppImage previously stored inside ~/.local/bin
            let legacy_appimage = paths.bin_dir.join("antigravity-manager.AppImage");
            let _ = fs::remove_file(&legacy_appimage);

            // Write a tiny shell wrapper in ~/.local/bin/antigravity-manager (no binary clutter)
            let _ = fs::remove_file(&paths.manager_bin);
            let wrapper = format!(
                "#!/bin/sh\nexec \"{}\" \"$@\"\n",
                paths.manager_appimage.display()
            );
            fs::write(&paths.manager_bin, wrapper)
                .map_err(|e| format!("write launcher wrapper failed: {e}"))?;
            let mut wperms = fs::metadata(&paths.manager_bin)
                .map_err(|e| format!("metadata failed: {e}"))?
                .permissions();
            wperms.set_mode(0o755);
            fs::set_permissions(&paths.manager_bin, wperms)
                .map_err(|e| format!("chmod wrapper failed: {e}"))?;

            let _ = fs::remove_file(&paths.update_symlink);
            let _ = symlink(&paths.manager_bin, &paths.update_symlink);
            let _ = write_manager_desktop_entry(paths);
            if is_autostart_enabled(paths) {
                let _ = set_autostart(paths, true);
            }
            if let Some(binary_path) = find_binary(&paths.install_dir) {
                let _ = write_desktop_entry(paths, &binary_path);
            }
            return Ok(());
        }
    }

    let current = env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
    let current_canon = fs::canonicalize(&current).unwrap_or(current);

    let target_canon = fs::canonicalize(&paths.manager_bin).ok();
    if target_canon.as_ref() != Some(&current_canon) {
        let tmp = paths.bin_dir.join(".antigravity-manager.tmp");
        fs::copy(&current_canon, &tmp).map_err(|e| format!("copy binary failed: {e}"))?;
        let mut perms = fs::metadata(&tmp)
            .map_err(|e| format!("metadata failed: {e}"))?
            .permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&tmp, perms).map_err(|e| format!("chmod failed: {e}"))?;
        fs::rename(&tmp, &paths.manager_bin).map_err(|e| format!("rename binary failed: {e}"))?;
    }

    let _ = fs::remove_file(&paths.update_symlink);
    let _ = symlink(&paths.manager_bin, &paths.update_symlink);
    let _ = write_manager_desktop_entry(paths);
    if is_autostart_enabled(paths) {
        let _ = set_autostart(paths, true);
    }
    if let Some(binary_path) = find_binary(&paths.install_dir) {
        let _ = write_desktop_entry(paths, &binary_path);
    }
    Ok(())
}

fn write_manager_desktop_entry(paths: &Paths) -> Result<(), String> {
    if is_externally_integrated(paths) {
        return Ok(());
    }
    if let Some(parent) = paths.manager_icon_file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(&paths.manager_icon_file, MANAGER_ICON_SVG);

    fs::create_dir_all(&paths.app_dir)
        .map_err(|e| format!("Failed to create applications dir: {e}"))?;
    let exec_path = if paths.manager_appimage.is_file() {
        &paths.manager_appimage
    } else {
        &paths.manager_bin
    };
    let content = format!(
        "[Desktop Entry]\n\
         Name=Antigravity Manager\n\
         Comment=Install, update, and manage Google Antigravity\n\
         Exec=\"{}\"\n\
         Icon=antigravity-manager\n\
         Terminal=false\n\
         Type=Application\n\
         Categories=Development;Utility;\n\
         StartupWMClass=antigravity-manager\n",
        exec_path.display()
    );
    fs::write(&paths.manager_desktop_file, content)
        .map_err(|e| format!("Failed to write manager desktop entry: {e}"))?;

    if crate::deps::command_exists("update-desktop-database") {
        let _ = Command::new("update-desktop-database")
            .arg(&paths.app_dir)
            .output();
    }
    Ok(())
}

pub fn cleanup_legacy_systemd(paths: &Paths) {
    let systemd_dir = paths.home.join(".config/systemd/user");
    let legacy_timer = systemd_dir.join("antigravity-update.timer");
    let legacy_service = systemd_dir.join("antigravity-update.service");
    let legacy_runner = paths.bin_dir.join("antigravity-scheduled-update");

    let mut removed = false;
    if crate::deps::command_exists("systemctl") {
        let _ = Command::new("systemctl")
            .args(["--user", "disable", "--now", "antigravity-update.timer"])
            .output();
    }
    for f in [legacy_timer, legacy_service, legacy_runner] {
        if f.exists() && fs::remove_file(&f).is_ok() {
            removed = true;
        }
    }
    if removed && crate::deps::command_exists("systemctl") {
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .output();
    }
}

pub fn set_autostart(paths: &Paths, enable: bool) -> Result<(), String> {
    cleanup_legacy_systemd(paths);
    if enable {
        let exe = persistent_manager_exe(paths);
        fs::create_dir_all(&paths.autostart_dir)
            .map_err(|e| format!("Failed to create autostart dir: {e}"))?;
        let content = format!(
            "[Desktop Entry]\n\
             Name=Antigravity Manager Tray\n\
             Comment=Background system tray and scheduled auto-updater for Antigravity\n\
             Exec=\"{}\" --tray\n\
             Icon=system-software-update\n\
             Terminal=false\n\
             Type=Application\n\
             Categories=Utility;\n\
             X-GNOME-Autostart-enabled=true\n",
            exe.display()
        );
        fs::write(&paths.autostart_file, content)
            .map_err(|e| format!("Failed to write autostart file: {e}"))?;
    } else if paths.autostart_file.exists() {
        fs::remove_file(&paths.autostart_file)
            .map_err(|e| format!("Failed to remove autostart file: {e}"))?;
    }
    Ok(())
}

pub fn find_binary(dir: &Path) -> Option<PathBuf> {
    for rel in [
        "antigravity",
        "bin/antigravity",
        "Antigravity",
        "bin/Antigravity",
    ] {
        let p = dir.join(rel);
        if p.is_file() {
            if let Ok(meta) = fs::metadata(&p) {
                if meta.permissions().mode() & 0o111 != 0 {
                    return Some(p);
                }
            }
        }
    }
    None
}

fn find_icon(dir: &Path) -> Option<PathBuf> {
    for rel in [
        "resources/app.asar.unpacked/icon.ico",
        "resources/app/assets/icon.png",
        "resources/app/resources/linux/antigravity.png",
        "resources/app/resources/linux/code.png",
        "resources/app/out/media/code-icon.svg",
    ] {
        let p = dir.join(rel);
        if p.is_file() {
            return Some(p);
        }
    }

    // Recursive fallback search up to depth 5 (preferring *antigravity*/*.png or .svg, largest size)
    let mut best: Option<(u8, u64, PathBuf)> = None;
    collect_icon_candidates(dir, 0, &mut best);
    best.map(|(_, _, p)| p)
}

/// Extracts the largest embedded PNG frame from a Windows .ico file (pure Rust, zero extra deps).
fn extract_png_from_ico(bytes: &[u8]) -> Option<&[u8]> {
    const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";
    if bytes.len() < 6 || bytes[0..4] != [0, 0, 1, 0] {
        return None;
    }
    let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
    let mut best: Option<(usize, &[u8])> = None;

    for i in 0..count {
        let entry_off = 6 + i * 16;
        if entry_off + 16 > bytes.len() {
            break;
        }
        let w = match bytes[entry_off] {
            0 => 256usize,
            n => n as usize,
        };
        let size = u32::from_le_bytes([
            bytes[entry_off + 8],
            bytes[entry_off + 9],
            bytes[entry_off + 10],
            bytes[entry_off + 11],
        ]) as usize;
        let offset = u32::from_le_bytes([
            bytes[entry_off + 12],
            bytes[entry_off + 13],
            bytes[entry_off + 14],
            bytes[entry_off + 15],
        ]) as usize;

        if offset + size <= bytes.len() && bytes[offset..offset + size].starts_with(PNG_MAGIC) {
            let slice = &bytes[offset..offset + size];
            if best.is_none_or(|(bw, _)| w > bw) {
                best = Some((w, slice));
            }
        }
    }

    best.map(|(_, slice)| slice)
}

fn collect_icon_candidates(dir: &Path, depth: usize, best: &mut Option<(u8, u64, PathBuf)>) {
    if depth > 5 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if path.is_dir() {
            if name == "node_modules" || name == "locales" || name == ".git" {
                continue;
            }
            collect_icon_candidates(&path, depth + 1, best);
            continue;
        }
        let is_png = name.ends_with(".png");
        let is_svg = name.ends_with(".svg");
        if !is_png && !is_svg {
            continue;
        }

        let priority = if name.contains("antigravity") {
            3
        } else if name.contains("logo") || name == "icon.png" || name == "icon.svg" {
            2
        } else if name.contains("icon") {
            1
        } else {
            continue;
        };

        let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let replace = match best {
            None => true,
            Some((bp, bs, _)) => priority > *bp || (priority == *bp && size > *bs),
        };
        if replace {
            *best = Some((priority, size, path));
        }
    }
}

fn install_app_icon(paths: &Paths) {
    let source = find_icon(&paths.install_dir);
    let _ = fs::remove_file(&paths.app_icon_png);
    let _ = fs::remove_file(&paths.app_icon_svg);

    match source {
        Some(ref p) if p.extension().and_then(|e| e.to_str()) == Some("ico") => {
            if let Ok(ico_bytes) = fs::read(p) {
                if let Some(png_bytes) = extract_png_from_ico(&ico_bytes) {
                    if let Some(parent) = paths.app_icon_png.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::write(&paths.app_icon_png, png_bytes);
                } else {
                    if let Some(parent) = paths.app_icon_svg.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                    let _ = fs::write(&paths.app_icon_svg, ANTIGRAVITY_FALLBACK_ICON_SVG);
                }
            }
        }
        Some(ref p) if p.extension().and_then(|e| e.to_str()) == Some("svg") => {
            if let Some(parent) = paths.app_icon_svg.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::copy(p, &paths.app_icon_svg);
        }
        Some(ref p) => {
            if let Some(parent) = paths.app_icon_png.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::copy(p, &paths.app_icon_png);
        }
        None => {
            if let Some(parent) = paths.app_icon_svg.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let _ = fs::write(&paths.app_icon_svg, ANTIGRAVITY_FALLBACK_ICON_SVG);
        }
    }

    let hicolor = paths.home.join(".local/share/icons/hicolor");
    if crate::deps::command_exists("gtk-update-icon-cache") {
        let _ = Command::new("gtk-update-icon-cache")
            .args(["-f", "-t"])
            .arg(&hicolor)
            .output();
    }
    if crate::deps::command_exists("kbuildsycoca6") {
        let _ = Command::new("kbuildsycoca6").output();
    } else if crate::deps::command_exists("kbuildsycoca5") {
        let _ = Command::new("kbuildsycoca5").output();
    }
}

fn build_http_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(300))
        .connect_timeout(Duration::from_secs(20))
        .user_agent("antigravity-manager/0.2")
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))
}

fn discover_download_url(client: &Client, arch: &str) -> Result<String, String> {
    let html = client
        .get(DOWNLOAD_PAGE)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .map_err(|e| format!("Failed to fetch {DOWNLOAD_PAGE}: {e}"))?;

    let url_re = Regex::new(&format!(
        r#"https://[^"'\s]+{}[^"'\s]*\.tar\.gz"#,
        regex::escape(arch)
    ))
    .map_err(|e| format!("Regex error: {e}"))?;

    if let Some(m) = url_re.find(&html) {
        return Ok(m.as_str().to_string());
    }

    let js_re = Regex::new(r#"(?:main|chunk)-[A-Za-z0-9_-]+\.js"#)
        .map_err(|e| format!("Regex error: {e}"))?;
    let mut seen = HashSet::new();

    for m in js_re.find_iter(&html) {
        let js_file = m.as_str();
        if !seen.insert(js_file.to_string()) {
            continue;
        }
        let js_url = format!("https://antigravity.google/{js_file}");
        if let Ok(resp) = client.get(&js_url).send().and_then(|r| r.error_for_status()) {
            if let Ok(body) = resp.text() {
                if let Some(found) = url_re.find(&body) {
                    return Ok(found.as_str().to_string());
                }
            }
        }
    }

    Err(format!(
        "Could not find a {arch} .tar.gz download link on {DOWNLOAD_PAGE}."
    ))
}

fn unique_temp_dir(prefix: &str) -> Result<PathBuf, String> {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = env::temp_dir().join(format!("{prefix}-{}-{ts}", std::process::id()));
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create temp dir: {e}"))?;
    Ok(dir)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheckOutcome {
    UpToDate,
    UpdateAvailable(String),
    Failed(String),
}

/// Dry-run update check: discovers the latest tarball URL and compares it against .install-meta
/// without downloading the archive.
pub fn check_for_update(paths: &Paths) -> CheckOutcome {
    let arch = match detect_arch() {
        Ok(a) => a,
        Err(e) => return CheckOutcome::Failed(e),
    };
    let client = match build_http_client() {
        Ok(c) => c,
        Err(e) => return CheckOutcome::Failed(e),
    };
    let url = match discover_download_url(&client, arch) {
        Ok(u) => u,
        Err(e) => return CheckOutcome::Failed(e),
    };
    if let Ok(meta) = fs::read_to_string(&paths.meta_file) {
        if meta.trim() == url && is_installed(paths) {
            return CheckOutcome::UpToDate;
        }
    }
    CheckOutcome::UpdateAvailable(url)
}

fn check_free_disk_space(dir: &Path, min_bytes: u64) -> Result<(), String> {
    let probe = if dir.exists() {
        dir
    } else {
        dir.parent().unwrap_or_else(|| Path::new("/"))
    };
    let Ok(out) = Command::new("df").args(["-PB1"]).arg(probe).output() else {
        return Ok(());
    };
    if !out.status.success() {
        return Ok(());
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    if let Some(line) = stdout.lines().nth(1) {
        if let Some(avail) = line.split_whitespace().nth(3).and_then(|s| s.parse::<u64>().ok()) {
            if avail < min_bytes {
                let avail_mb = avail as f64 / (1024.0 * 1024.0);
                let need_gb = min_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
                return Err(format!(
                    "Not enough free disk space in {} ({avail_mb:.0} MB available; need at least {need_gb:.1} GB).",
                    probe.display()
                ));
            }
        }
    }
    Ok(())
}

pub fn install_or_update<F>(
    paths: &Paths,
    force: bool,
    source_override: Option<&str>,
    cancel: Option<&AtomicBool>,
    mut on_event: F,
) -> InstallOutcome
where
    F: FnMut(ProgressEvent),
{
    let _op_lock = match acquire_op_lock(paths) {
        Ok(lock) => lock,
        Err(e) => {
            on_event(ProgressEvent::Log(format!("Error: {e}")));
            return InstallOutcome::Failed(e);
        }
    };

    let was_installed = is_installed(paths);

    if !force && is_antigravity_running(&paths.install_dir) {
        on_event(ProgressEvent::Log(format!(
            "Antigravity is currently running from {}. Close it first or use Force Update.",
            paths.install_dir.display()
        )));
        return InstallOutcome::AppRunning;
    }

    let arch = match detect_arch() {
        Ok(a) => a,
        Err(e) => return InstallOutcome::Failed(e),
    };

    const MIN_FREE_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB
    if let Err(e) = check_free_disk_space(&paths.home, MIN_FREE_BYTES) {
        on_event(ProgressEvent::Log(format!("Error: {e}")));
        return InstallOutcome::Failed(e);
    }

    let tmp_dir = match unique_temp_dir("antigravity-install") {
        Ok(d) => d,
        Err(e) => return InstallOutcome::Failed(e),
    };
    let tarball_path = tmp_dir.join("Antigravity.tar.gz");

    let result = (|| -> Result<InstallOutcome, String> {
        let client = build_http_client()?;
        let source_id: String;

        if let Some(src) = source_override {
            let local = Path::new(src);
            if local.is_file() {
                on_event(ProgressEvent::Status("Copying local tarball...".into()));
                on_event(ProgressEvent::Log(format!("Using local tarball: {src}")));
                fs::copy(local, &tarball_path)
                    .map_err(|e| format!("Failed to copy local tarball: {e}"))?;
                source_id = format!("local:{src}");
            } else {
                on_event(ProgressEvent::Status("Downloading tarball...".into()));
                on_event(ProgressEvent::Log(format!("Downloading: {src}")));
                if !download_file(&client, src, &tarball_path, cancel, &mut on_event)? {
                    return Ok(InstallOutcome::Cancelled);
                }
                source_id = src.to_string();
            }
        } else {
            on_event(ProgressEvent::Status(format!(
                "Checking {DOWNLOAD_PAGE} for latest {arch} build..."
            )));
            on_event(ProgressEvent::Log(format!(
                "Checking {DOWNLOAD_PAGE} ({arch})..."
            )));
            let url = discover_download_url(&client, arch)?;

            if !force {
                if let Ok(meta) = fs::read_to_string(&paths.meta_file) {
                    if meta.trim() == url && was_installed {
                        on_event(ProgressEvent::Log(format!(
                            "Antigravity is already up to date ({url})."
                        )));
                        return Ok(InstallOutcome::AlreadyUpToDate);
                    }
                }
            }

            on_event(ProgressEvent::Status("Downloading Antigravity...".into()));
            on_event(ProgressEvent::Log(format!("Downloading: {url}")));
            if !download_file(&client, &url, &tarball_path, cancel, &mut on_event)? {
                return Ok(InstallOutcome::Cancelled);
            }
            source_id = url;
        }

        // Pure-Rust tar.gz extraction
        on_event(ProgressEvent::Extracting);
        on_event(ProgressEvent::Status("Extracting archive...".into()));
        on_event(ProgressEvent::Log("Extracting archive (pure Rust)...".into()));

        let extract_dir = tmp_dir.join("extract");
        fs::create_dir_all(&extract_dir)
            .map_err(|e| format!("Failed to create extract dir: {e}"))?;

        let tar_gz = File::open(&tarball_path)
            .map_err(|e| format!("Failed to open downloaded archive: {e}"))?;
        let dec = GzDecoder::new(tar_gz);
        let mut archive = Archive::new(dec);
        archive
            .unpack(&extract_dir)
            .map_err(|e| format!("Failed to extract tarball: {e}"))?;

        // Flatten single top-level directory
        let mut top_entries: Vec<PathBuf> = fs::read_dir(&extract_dir)
            .map_err(|e| format!("Failed to inspect extracted dir: {e}"))?
            .flatten()
            .map(|e| e.path())
            .collect();

        let stage_dir = if top_entries.len() == 1 && top_entries[0].is_dir() {
            top_entries.remove(0)
        } else {
            extract_dir
        };

        if find_binary(&stage_dir).is_none() {
            return Err("Could not find the antigravity executable inside the archive.".into());
        }

        // Move into ~/Antigravity (with rollback if rename fails across filesystems, fallback to copy)
        on_event(ProgressEvent::Status("Installing into ~/Antigravity...".into()));
        let backup_dir = if paths.install_dir.exists() {
            let bak = paths.home.join(format!(".Antigravity.bak.{}", std::process::id()));
            fs::rename(&paths.install_dir, &bak)
                .map_err(|e| format!("Failed to back up existing ~/Antigravity: {e}"))?;
            Some(bak)
        } else {
            None
        };

        if let Err(move_err) = move_dir(&stage_dir, &paths.install_dir) {
            if let Some(ref bak) = backup_dir {
                let _ = fs::rename(bak, &paths.install_dir);
            }
            return Err(format!("Failed to install into ~/Antigravity: {move_err}"));
        }

        if let Some(bak) = backup_dir {
            let _ = fs::remove_dir_all(bak);
        }

        fs::write(&paths.meta_file, format!("{source_id}\n"))
            .map_err(|e| format!("Failed to write .install-meta: {e}"))?;

        let binary_path = find_binary(&paths.install_dir)
            .ok_or_else(|| "Installed binary missing after move.".to_string())?;
        fs::create_dir_all(&paths.bin_dir).map_err(|e| format!("create bin_dir: {e}"))?;
        let _ = fs::remove_file(&paths.app_symlink);
        symlink(&binary_path, &paths.app_symlink)
            .map_err(|e| format!("Failed to symlink antigravity: {e}"))?;

        write_desktop_entry(paths, &binary_path)?;

        on_event(ProgressEvent::Log(format!(
            "Installed Antigravity to: {}",
            paths.install_dir.display()
        )));
        on_event(ProgressEvent::Log(format!(
            "Desktop entry: {}",
            paths.desktop_file.display()
        )));

        Ok(if was_installed {
            InstallOutcome::Updated
        } else {
            InstallOutcome::Installed
        })
    })();

    let _ = fs::remove_dir_all(&tmp_dir);

    match result {
        Ok(outcome) => outcome,
        Err(err) => {
            on_event(ProgressEvent::Log(format!("Error: {err}")));
            InstallOutcome::Failed(err)
        }
    }
}

fn download_file<F>(
    client: &Client,
    url: &str,
    dest: &Path,
    cancel: Option<&AtomicBool>,
    on_event: &mut F,
) -> Result<bool, String>
where
    F: FnMut(ProgressEvent),
{
    const MAX_ATTEMPTS: usize = 3;
    let mut last_err = String::new();

    for attempt in 1..=MAX_ATTEMPTS {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            on_event(ProgressEvent::Log("Download cancelled by user.".into()));
            return Ok(false);
        }
        match download_file_once(client, url, dest, cancel, on_event) {
            Ok(done) => return Ok(done),
            Err(err) => {
                last_err = err;
                let _ = fs::remove_file(dest);
                if attempt < MAX_ATTEMPTS {
                    let wait_secs = (attempt * 2) as u64;
                    on_event(ProgressEvent::Log(format!(
                        "Attempt {attempt}/{MAX_ATTEMPTS} failed ({last_err}). Retrying in {wait_secs}s..."
                    )));
                    for _ in 0..(wait_secs * 4) {
                        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
                            on_event(ProgressEvent::Log("Download cancelled by user.".into()));
                            return Ok(false);
                        }
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }
            }
        }
    }

    Err(format!(
        "Download failed after {MAX_ATTEMPTS} attempts: {last_err}"
    ))
}

fn download_file_once<F>(
    client: &Client,
    url: &str,
    dest: &Path,
    cancel: Option<&AtomicBool>,
    on_event: &mut F,
) -> Result<bool, String>
where
    F: FnMut(ProgressEvent),
{
    let mut resp = client
        .get(url)
        .send()
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("Download failed: {e}"))?;

    let total = resp.content_length();
    let mut file = File::create(dest).map_err(|e| format!("Failed to create temp file: {e}"))?;
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;

    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            on_event(ProgressEvent::Log("Download cancelled by user.".into()));
            return Ok(false);
        }
        let n = resp
            .read(&mut buf)
            .map_err(|e| format!("Read error during download: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])
            .map_err(|e| format!("Write error during download: {e}"))?;
        downloaded += n as u64;
        on_event(ProgressEvent::Download { downloaded, total });
    }
    file.flush().map_err(|e| format!("Flush error: {e}"))?;
    Ok(true)
}

fn move_dir(src: &Path, dst: &Path) -> io::Result<()> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_dir_recursive(src, dst)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let target = dst.join(entry.file_name());
        if file_type.is_symlink() {
            let link_target = fs::read_link(entry.path())?;
            symlink(link_target, target)?;
        } else if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
            let perms = fs::metadata(entry.path())?.permissions();
            fs::set_permissions(&target, perms)?;
        }
    }
    Ok(())
}

fn write_desktop_entry(paths: &Paths, binary_path: &Path) -> Result<(), String> {
    fs::create_dir_all(&paths.app_dir)
        .map_err(|e| format!("Failed to create applications dir: {e}"))?;
    install_app_icon(paths);

    let sandbox_flag = if read_no_sandbox(paths) {
        " --no-sandbox"
    } else {
        ""
    };
    let wayland_flag = if read_wayland(paths) {
        " --ozone-platform-hint=auto"
    } else {
        ""
    };

    let content = format!(
        "[Desktop Entry]\n\
         Name=Antigravity\n\
         Comment=Google Antigravity\n\
         Exec=\"{}\"{sandbox_flag}{wayland_flag} %U\n\
         Icon=antigravity\n\
         Terminal=false\n\
         Type=Application\n\
         Categories=Development;IDE;\n\
         MimeType=x-scheme-handler/antigravity;\n\
         StartupWMClass=Antigravity\n\
         Actions=Update;\n\
         \n\
         [Desktop Action Update]\n\
         Name=Update Antigravity\n\
         Exec=\"{}\"\n",
        binary_path.display(),
        persistent_manager_exe(paths).display()
    );
    fs::write(&paths.desktop_file, content)
        .map_err(|e| format!("Failed to write desktop entry: {e}"))?;

    if crate::deps::command_exists("update-desktop-database") {
        let _ = Command::new("update-desktop-database")
            .arg(&paths.app_dir)
            .output();
    }
    if crate::deps::command_exists("xdg-mime") {
        let _ = Command::new("xdg-mime")
            .args([
                "default",
                "antigravity.desktop",
                "x-scheme-handler/antigravity",
            ])
            .output();
    }
    Ok(())
}

pub fn repair_integration(paths: &Paths) -> Result<(), String> {
    let binary_path = find_binary(&paths.install_dir)
        .ok_or_else(|| "Antigravity is not installed in ~/Antigravity.".to_string())?;
    fs::create_dir_all(&paths.bin_dir).map_err(|e| format!("create bin_dir failed: {e}"))?;
    let _ = fs::remove_file(&paths.app_symlink);
    symlink(&binary_path, &paths.app_symlink)
        .map_err(|e| format!("Failed to recreate antigravity symlink: {e}"))?;
    write_desktop_entry(paths, &binary_path)?;
    if is_manager_installed(paths) && !is_externally_integrated(paths) {
        let _ = write_manager_desktop_entry(paths);
    }
    Ok(())
}

pub fn format_status_summary(paths: &Paths, deps_report: &crate::deps::DependencyReport) -> String {
    let installed = is_installed(paths);
    let version = read_installed_version(&paths.install_dir);
    let app_running = is_antigravity_running(&paths.install_dir);
    let tray_running = is_tray_running(paths);
    let autostart = is_autostart_enabled(paths);
    let auto_check = read_auto_check(paths);
    let hour = read_schedule_hour(paths);
    let wayland = read_wayland(paths);
    let no_sandbox = read_no_sandbox(paths);

    let missing = if deps_report.missing.is_empty() {
        "none".to_string()
    } else {
        deps_report
            .missing
            .iter()
            .map(|m| m.package.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };

    let sched = if auto_check {
        format!("enabled ({})", format_hour(hour))
    } else {
        "paused".to_string()
    };

    format!(
        "Antigravity Manager Status\n\
         - Manager version: v{}\n\
         - Running as AppImage: {} (externally integrated: {})\n\
         - Distro: {}\n\
         - glibc: {}\n\
         - Antigravity installed: {} ({})\n\
         - Antigravity running: {}\n\
         - Tray running: {} (autostart: {}, daily check: {})\n\
         - Flags: wayland={}, no_sandbox={}\n\
         - Missing deps: {}",
        env!("CARGO_PKG_VERSION"),
        is_running_as_appimage(),
        is_externally_integrated(paths),
        deps_report.distro.pretty_name,
        deps_report.glibc_version.as_deref().unwrap_or("unknown"),
        installed,
        version.as_deref().unwrap_or("unknown"),
        app_running,
        tray_running,
        autostart,
        sched,
        wayland,
        no_sandbox,
        missing,
    )
}

pub fn launch_antigravity(paths: &Paths) -> Result<(), String> {
    if is_antigravity_running(&paths.install_dir) {
        return Err("Antigravity is already running.".to_string());
    }
    let bin = find_binary(&paths.install_dir)
        .ok_or_else(|| "Antigravity is not installed in ~/Antigravity.".to_string())?;
    let mut cmd = Command::new(bin);
    if read_no_sandbox(paths) {
        cmd.arg("--no-sandbox");
    }
    if read_wayland(paths) {
        cmd.arg("--ozone-platform-hint=auto");
    }
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to launch Antigravity: {e}"))
}

pub fn install_agy_cli<F>(mut on_event: F) -> Result<(), String>
where
    F: FnMut(ProgressEvent),
{
    on_event(ProgressEvent::Status("Downloading agy CLI installer...".into()));
    on_event(ProgressEvent::Log(format!("Fetching {AGY_CLI_INSTALL_URL}...")));
    let client = build_http_client()?;
    let script = client
        .get(AGY_CLI_INSTALL_URL)
        .send()
        .and_then(|r| r.error_for_status())
        .and_then(|r| r.text())
        .map_err(|e| format!("Failed to fetch agy CLI installer: {e}"))?;

    on_event(ProgressEvent::Status("Installing agy CLI...".into()));
    let mut child = Command::new("bash")
        .arg("-s")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch bash for agy installer: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(script.as_bytes())
            .map_err(|e| format!("Failed to pipe installer script: {e}"))?;
    }

    let out = child
        .wait_with_output()
        .map_err(|e| format!("agy CLI installer failed: {e}"))?;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if !line.trim().is_empty() {
            on_event(ProgressEvent::Log(line.to_string()));
        }
    }
    for line in String::from_utf8_lossy(&out.stderr).lines() {
        if !line.trim().is_empty() {
            on_event(ProgressEvent::Log(line.to_string()));
        }
    }

    if out.status.success() {
        on_event(ProgressEvent::Log("agy CLI installed successfully.".into()));
        Ok(())
    } else {
        Err(format!(
            "agy CLI installer exited with code {}",
            out.status.code().unwrap_or(1)
        ))
    }
}

pub fn uninstall_antigravity<F>(
    paths: &Paths,
    remove_manager: bool,
    mut on_event: F,
) -> Result<(), String>
where
    F: FnMut(ProgressEvent),
{
    let _op_lock = acquire_op_lock(paths)?;

    if is_antigravity_running(&paths.install_dir) {
        return Err(format!(
            "Antigravity is currently running from {}. Close it first before uninstalling.",
            paths.install_dir.display()
        ));
    }

    on_event(ProgressEvent::Status("Uninstalling Antigravity...".into()));

    if paths.install_dir.exists() {
        fs::remove_dir_all(&paths.install_dir)
            .map_err(|e| format!("Failed to remove {}: {e}", paths.install_dir.display()))?;
        on_event(ProgressEvent::Log(format!(
            "Removed {}",
            paths.install_dir.display()
        )));
    }

    for f in [
        &paths.app_symlink,
        &paths.desktop_file,
        &paths.app_icon_png,
        &paths.app_icon_svg,
    ] {
        if f.exists() || f.symlink_metadata().is_ok() {
            fs::remove_file(f)
                .map_err(|e| format!("Failed to remove {}: {e}", f.display()))?;
            on_event(ProgressEvent::Log(format!("Removed {}", f.display())));
        }
    }

    if crate::deps::command_exists("update-desktop-database") {
        let _ = Command::new("update-desktop-database")
            .arg(&paths.app_dir)
            .output();
    }

    if remove_manager {
        cleanup_legacy_systemd(paths);
        let _ = set_autostart(paths, false);
        stop_tray_by_pid(paths);
        let legacy_appimage = paths.bin_dir.join("antigravity-manager.AppImage");
        for f in [
            &paths.update_symlink,
            &paths.manager_bin,
            &paths.manager_appimage,
            &legacy_appimage,
            &paths.manager_desktop_file,
            &paths.manager_icon_file,
            &paths.schedule_config_file,
        ] {
            if f.exists() || f.symlink_metadata().is_ok() {
                let _ = fs::remove_file(f);
                on_event(ProgressEvent::Log(format!("Removed {}", f.display())));
            }
        }
        on_event(ProgressEvent::Log(
            "Removed tray autostart and manager binaries.".into(),
        ));
    }

    on_event(ProgressEvent::Log(
        "Uninstall complete. Your settings/auth in ~/.gemini were preserved.".into(),
    ));
    Ok(())
}
