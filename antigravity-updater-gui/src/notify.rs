use std::collections::HashMap;
use std::process::Command;
use zbus::blocking::Connection;
use zbus::zvariant::Value;

/// Returns true if the desktop session appears active and unlocked.
pub fn is_screen_active() -> bool {
    if let Ok(conn) = Connection::session() {
        let reply = conn.call_method(
            Some("org.freedesktop.ScreenSaver"),
            "/ScreenSaver",
            Some("org.freedesktop.ScreenSaver"),
            "GetActive",
            &(),
        );
        if let Ok(msg) = reply {
            if let Ok(locked) = msg.body().deserialize::<bool>() {
                return !locked;
            }
        }
    }

    // Fallback: check loginctl if available
    if let Ok(user) = std::env::var("USER") {
        if let Ok(out) = Command::new("loginctl")
            .args(["list-sessions", "--no-legend"])
            .output()
        {
            let stdout = String::from_utf8_lossy(&out.stdout);
            for line in stdout.lines() {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 3 && cols[2] == user {
                    let sid = cols[0];
                    let active = Command::new("loginctl")
                        .args(["show-session", sid, "-p", "Active", "--value"])
                        .output()
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "yes")
                        .unwrap_or(false);
                    let locked = Command::new("loginctl")
                        .args(["show-session", sid, "-p", "LockedHint", "--value"])
                        .output()
                        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "yes")
                        .unwrap_or(false);
                    if active && !locked {
                        return true;
                    }
                }
            }
        }
    }

    true
}

/// Sends a native Linux desktop notification via org.freedesktop.Notifications.
pub fn send_notification(summary: &str, body: &str, critical: bool, check_screen: bool) {
    if check_screen && !is_screen_active() {
        return;
    }

    let urgency: u8 = if critical { 2 } else { 1 };
    if let Ok(conn) = Connection::session() {
        let mut hints: HashMap<&str, Value<'_>> = HashMap::new();
        hints.insert("urgency", Value::U8(urgency));
        let actions: Vec<&str> = Vec::new();
        let res = conn.call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                "Antigravity Updater",
                0u32,
                "system-software-update",
                summary,
                body,
                actions,
                hints,
                5000i32,
            ),
        );
        if res.is_ok() {
            return;
        }
    }

    // Fallback to notify-send if D-Bus call failed
    let urgency_str = if critical { "critical" } else { "normal" };
    let _ = Command::new("notify-send")
        .args(["-u", urgency_str, "-a", "Antigravity Updater", summary, body])
        .status();
}
