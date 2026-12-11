//! Desktop session variables, from the environment or systemd.

use super::Wm;

const SESSION_VARS: [&str; 9] = [
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "NIRI_SOCKET",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "DBUS_SESSION_BUS_ADDRESS",
];
pub(super) const SESSION_POLL: std::time::Duration = std::time::Duration::from_secs(5);

static SESSION: std::sync::RwLock<Vec<(String, std::ffi::OsString)>> =
    std::sync::RwLock::new(Vec::new());

pub fn session_var(name: &str) -> Option<std::ffi::OsString> {
    if let Some(value) = std::env::var_os(name).filter(|v| !v.is_empty()) {
        return Some(value);
    }
    let session = SESSION.read().unwrap_or_else(|e| e.into_inner());
    session
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.clone())
}

#[doc(hidden)]
pub fn clear_session_environment() {
    SESSION.write().unwrap_or_else(|e| e.into_inner()).clear();
}

pub fn parse_session_environment(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .filter(|(key, value)| SESSION_VARS.contains(key) && !value.is_empty())
        .map(|(key, value)| (key.into(), value.into()))
        .collect()
}

pub(super) async fn import_session_environment() {
    let Ok(output) = tokio::process::Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
    else {
        return;
    };
    if !output.status.success() {
        return;
    }
    let found = parse_session_environment(&String::from_utf8_lossy(&output.stdout));
    let mut session = SESSION.write().unwrap_or_else(|e| e.into_inner());
    *session = found.into_iter().map(|(k, v)| (k, v.into())).collect();
}

pub(super) fn wayland() -> bool {
    session_var("WAYLAND_DISPLAY").is_some()
        || session_var("XDG_SESSION_TYPE").is_some_and(|kind| kind == "wayland")
}

pub fn unsupported_desktop() -> Option<String> {
    if Wm::detect().is_some() || !wayland() {
        return None;
    }
    let name = session_var("XDG_CURRENT_DESKTOP").map_or_else(
        || "this desktop".into(),
        |d| d.to_string_lossy().into_owned(),
    );
    Some(format!("{name} on Wayland"))
}
