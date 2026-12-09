use std::fs;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Debug)]
pub enum DistroFamily {
    Fedora,
    Debian,
    Arch,
    OpenSuse,
    Other,
}

#[derive(Clone, Debug)]
pub struct DistroInfo {
    pub pretty_name: String,
    pub family: DistroFamily,
}

#[derive(Clone, Debug)]
pub struct MissingDep {
    pub label: String,
    pub package: String,
    pub reason: String,
}

#[derive(Clone, Debug)]
pub struct DependencyReport {
    pub distro: DistroInfo,
    pub glibc_version: Option<String>,
    pub missing: Vec<MissingDep>,
    pub install_command: Option<String>,
}

fn detect_glibc_version() -> Option<String> {
    let out = Command::new("ldd").arg("--version").output().ok()?;
    let first_line = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .to_string();
    if !first_line.to_lowercase().contains("glibc")
        && !first_line.to_lowercase().contains("gnu libc")
    {
        return None;
    }
    first_line
        .split_whitespace()
        .last()
        .map(|s| s.to_string())
}

fn glibc_meets_minimum(ver: &str, min_major: u32, min_minor: u32) -> bool {
    let mut parts = ver.split('.');
    let major = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    major > min_major || (major == min_major && minor >= min_minor)
}

pub fn detect_distro() -> DistroInfo {
    let mut pretty = "Linux".to_string();
    let mut id = String::new();
    let mut id_like = String::new();

    if let Ok(content) = fs::read_to_string("/etc/os-release") {
        for line in content.lines() {
            if let Some(v) = line.strip_prefix("PRETTY_NAME=") {
                pretty = v.trim_matches('"').to_string();
            } else if let Some(v) = line.strip_prefix("ID=") {
                id = v.trim_matches('"').to_lowercase();
            } else if let Some(v) = line.strip_prefix("ID_LIKE=") {
                id_like = v.trim_matches('"').to_lowercase();
            }
        }
    }

    let combined = format!("{id} {id_like}");
    let family = if combined.contains("fedora")
        || combined.contains("rhel")
        || combined.contains("centos")
        || combined.contains("rocky")
        || combined.contains("alma")
    {
        DistroFamily::Fedora
    } else if combined.contains("debian") || combined.contains("ubuntu") || combined.contains("mint")
    {
        DistroFamily::Debian
    } else if combined.contains("arch") || combined.contains("manjaro") || combined.contains("endeavour")
    {
        DistroFamily::Arch
    } else if combined.contains("suse") {
        DistroFamily::OpenSuse
    } else {
        DistroFamily::Other
    };

    DistroInfo {
        pretty_name: pretty,
        family,
    }
}

fn load_ldconfig_cache() -> String {
    Command::new("ldconfig")
        .arg("-p")
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

fn has_shared_lib(ld_cache: &str, lib_name: &str) -> bool {
    if !ld_cache.is_empty() {
        return ld_cache.contains(lib_name);
    }
    for dir in [
        "/usr/lib64",
        "/usr/lib",
        "/usr/lib/x86_64-linux-gnu",
        "/usr/lib/aarch64-linux-gnu",
        "/lib64",
        "/lib",
    ] {
        if Path::new(dir).join(lib_name).exists() {
            return true;
        }
    }
    false
}

pub fn command_exists(name: &str) -> bool {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in path_var.split(':') {
            let p = Path::new(dir).join(name);
            if p.is_file() {
                return true;
            }
        }
    }
    false
}

struct DepSpec {
    label: &'static str,
    lib_or_cmd: &'static str,
    is_cmd: bool,
    reason: &'static str,
    fedora: &'static str,
    debian: &'static str,
    arch: &'static str,
    opensuse: &'static str,
}

const REQUIRED_DEPS: &[DepSpec] = &[
    DepSpec {
        label: "NSS (libnss3)",
        lib_or_cmd: "libnss3.so",
        is_cmd: false,
        reason: "Required by Antigravity Chromium/Electron runtime",
        fedora: "nss",
        debian: "libnss3",
        arch: "nss",
        opensuse: "mozilla-nss",
    },
    DepSpec {
        label: "GBM (libgbm)",
        lib_or_cmd: "libgbm.so.1",
        is_cmd: false,
        reason: "Required for GPU/Wayland rendering",
        fedora: "mesa-libgbm",
        debian: "libgbm1",
        arch: "mesa",
        opensuse: "libgbm1",
    },
    DepSpec {
        label: "GTK 3 (libgtk-3)",
        lib_or_cmd: "libgtk-3.so.0",
        is_cmd: false,
        reason: "Required for Electron file dialogs & desktop integration",
        fedora: "gtk3",
        debian: "libgtk-3-0",
        arch: "gtk3",
        opensuse: "libgtk-3-0",
    },
    DepSpec {
        label: "ALSA (libasound)",
        lib_or_cmd: "libasound.so.2",
        is_cmd: false,
        reason: "Required by Chromium audio subsystem",
        fedora: "alsa-lib",
        debian: "libasound2",
        arch: "alsa-lib",
        opensuse: "libasound2",
    },
    DepSpec {
        label: "libsecret",
        lib_or_cmd: "libsecret-1.so.0",
        is_cmd: false,
        reason: "Required for secure credential/login storage",
        fedora: "libsecret",
        debian: "libsecret-1-0",
        arch: "libsecret",
        opensuse: "libsecret-1-0",
    },
    DepSpec {
        label: "D-Bus (libdbus-1)",
        lib_or_cmd: "libdbus-1.so.3",
        is_cmd: false,
        reason: "Required for desktop notifications, tray, and IPC",
        fedora: "dbus-libs",
        debian: "libdbus-1-3",
        arch: "dbus",
        opensuse: "libdbus-1-3",
    },
    DepSpec {
        label: "DRM (libdrm)",
        lib_or_cmd: "libdrm.so.2",
        is_cmd: false,
        reason: "Required for Chromium/Electron hardware acceleration",
        fedora: "libdrm",
        debian: "libdrm2",
        arch: "libdrm",
        opensuse: "libdrm2",
    },
    DepSpec {
        label: "xkbcommon (libxkbcommon)",
        lib_or_cmd: "libxkbcommon.so.0",
        is_cmd: false,
        reason: "Required for Wayland/X11 keyboard input",
        fedora: "libxkbcommon",
        debian: "libxkbcommon0",
        arch: "libxkbcommon",
        opensuse: "libxkbcommon0",
    },
    DepSpec {
        label: "git",
        lib_or_cmd: "git",
        is_cmd: true,
        reason: "Needed by Antigravity & agy CLI for repository workflows",
        fedora: "git",
        debian: "git",
        arch: "git",
        opensuse: "git",
    },
];

pub fn check_dependencies() -> DependencyReport {
    let distro = detect_distro();
    let glibc_version = detect_glibc_version();
    let ld_cache = load_ldconfig_cache();
    let mut missing = Vec::new();

    match &glibc_version {
        None => missing.push(MissingDep {
            label: "GNU C Library (glibc >= 2.28)".to_string(),
            package: "glibc".to_string(),
            reason: "Required by ./antigravity (musl-only distros like Alpine need a glibc compatibility layer)".to_string(),
        }),
        Some(v) if !glibc_meets_minimum(v, 2, 28) => missing.push(MissingDep {
            label: format!("GNU C Library (found glibc {v}, need >= 2.28)"),
            package: "glibc".to_string(),
            reason: "Required by ./antigravity binary".to_string(),
        }),
        _ => {}
    }

    for spec in REQUIRED_DEPS {
        let present = if spec.is_cmd {
            command_exists(spec.lib_or_cmd)
        } else {
            has_shared_lib(&ld_cache, spec.lib_or_cmd)
        };

        if !present {
            let pkg = match distro.family {
                DistroFamily::Fedora => spec.fedora,
                DistroFamily::Debian => spec.debian,
                DistroFamily::Arch => spec.arch,
                DistroFamily::OpenSuse => spec.opensuse,
                DistroFamily::Other => spec.fedora,
            };
            missing.push(MissingDep {
                label: spec.label.to_string(),
                package: pkg.to_string(),
                reason: spec.reason.to_string(),
            });
        }
    }

    let install_command = if missing.is_empty() {
        None
    } else {
        let pkgs: Vec<&str> = missing.iter().map(|m| m.package.as_str()).collect();
        let pkg_list = pkgs.join(" ");
        let cmd = match distro.family {
            DistroFamily::Fedora => format!("sudo dnf install -y {pkg_list}"),
            DistroFamily::Debian => format!("sudo apt update && sudo apt install -y {pkg_list}"),
            DistroFamily::Arch => format!("sudo pacman -S --needed {pkg_list}"),
            DistroFamily::OpenSuse => format!("sudo zypper install -y {pkg_list}"),
            DistroFamily::Other => format!("Install packages: {pkg_list}"),
        };
        Some(cmd)
    };

    DependencyReport {
        distro,
        glibc_version,
        missing,
        install_command,
    }
}
