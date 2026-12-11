//! Hyprland.

use super::{Window, session::session_var};
use serde_json::Value;
#[cfg(unix)]
use std::io;

#[cfg(unix)]
pub(super) async fn watch_hyprland(
    changed: std::sync::Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
) {
    use tokio::io::AsyncBufReadExt;
    loop {
        if let Some(path) = event_socket()
            && let Ok(stream) = tokio::net::UnixStream::connect(path).await
        {
            let mut lines = tokio::io::BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let (name, payload) = line.split_once(">>").unwrap_or((line.as_str(), ""));
                if name == "activewindowv2" {
                    active.send_replace(event_address(payload));
                    continue;
                }
                if matches!(
                    name,
                    "openwindow"
                        | "closewindow"
                        | "movewindow"
                        | "movewindowv2"
                        | "changefloatingmode"
                        | "moveworkspace"
                        | "moveworkspacev2"
                        | "renameworkspace"
                ) {
                    changed.notify_one();
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

pub fn event_address(payload: &str) -> Option<String> {
    let payload = payload.trim();
    if payload.is_empty() {
        return None;
    }
    if payload.starts_with("0x") {
        return Some(payload.into());
    }
    Some(format!("0x{payload}"))
}

pub fn hyprland_instance() -> Option<std::path::PathBuf> {
    let hypr = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("hypr");
    if let Some(signature) = session_var("HYPRLAND_INSTANCE_SIGNATURE") {
        let dir = hypr.join(signature);
        if dir.join(".socket.sock").exists() {
            return Some(dir);
        }
    }
    let mut live: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(hypr)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            let lock = std::fs::read_to_string(dir.join("hyprland.lock")).ok()?;
            let pid: i32 = lock.lines().next()?.trim().parse().ok()?;
            let alive = crate::sys::stat(pid).is_ok_and(|stat| stat.is_some());
            if !alive || !dir.join(".socket.sock").exists() {
                return None;
            }
            Some((entry.metadata().and_then(|m| m.modified()).ok()?, dir))
        })
        .collect();
    live.sort();
    live.pop().map(|(_, dir)| dir)
}

pub(super) fn event_socket() -> Option<std::path::PathBuf> {
    Some(hyprland_instance()?.join(".socket2.sock"))
}

#[cfg(unix)]
pub async fn hyprland_request(request: &str) -> io::Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let path = hyprland_instance()
        .ok_or_else(|| io::Error::other("no hyprland instance"))?
        .join(".socket.sock");
    let exchange = async {
        let mut stream = tokio::net::UnixStream::connect(path).await?;
        stream.write_all(request.as_bytes()).await?;
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).await?;
        Ok(reply)
    };
    tokio::time::timeout(std::time::Duration::from_millis(750), exchange).await?
}

pub(super) static TILED: std::sync::LazyLock<std::sync::Mutex<Tiled>> =
    std::sync::LazyLock::new(Default::default);

#[cfg(unix)]
pub(super) async fn focus_hyprland(address: &str) -> std::io::Result<()> {
    let valid = address.strip_prefix("0x").is_some_and(|s| {
        !s.is_empty() && s.len() <= 32 && s.bytes().all(|c| c.is_ascii_hexdigit())
    });
    if !valid {
        return Err(std::io::Error::other("invalid window address"));
    }
    let lua = format!("eval hl.dispatch(hl.dsp.focus({{ window = \"address:{address}\" }}))");
    if hyprland_request(&lua).await?.trim_ascii() == b"ok" {
        return Ok(());
    }
    let legacy = hyprland_request(&format!("dispatch focuswindow address:{address}")).await?;
    if legacy.trim_ascii() == b"ok" {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "hyprland focus failed: {}",
        String::from_utf8_lossy(&legacy).trim()
    )))
}

#[derive(Default)]
pub struct Tiled {
    at: std::collections::HashMap<String, (i64, i64)>,
}

impl Tiled {
    pub fn freeze(&mut self, clients: &Value, windows: &mut [Window]) {
        let fullscreen: std::collections::HashSet<&str> = clients
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["fullscreen"].as_i64().is_some_and(|f| f != 0))
            .filter_map(|c| c["address"].as_str())
            .collect();
        self.at
            .retain(|address, _| windows.iter().any(|w| w.address == *address));
        for window in windows {
            if !fullscreen.contains(window.address.as_str()) {
                self.at.insert(window.address.clone(), window.at);
                continue;
            }
            if let Some(at) = self.at.get(&window.address) {
                window.at = *at;
            }
        }
    }
}

pub fn parse_hyprland_windows(clients: &Value) -> Vec<Window> {
    let mut out = Vec::new();
    for client in clients.as_array().into_iter().flatten() {
        let (Some(address), Some(pid)) = (
            client["address"].as_str(),
            client["pid"].as_i64().and_then(|p| i32::try_from(p).ok()),
        ) else {
            continue;
        };
        if client["mapped"] != true {
            continue;
        }
        let workspace = match (client["workspace"]["id"].as_i64(), client["at"][0].as_i64()) {
            (Some(workspace), Some(_)) if client["at"][1].as_i64().is_some() => workspace,
            _ => 0,
        };
        out.push(Window {
            address: address.into(),
            pid,
            class: client["class"].as_str().unwrap_or("").into(),
            title: client["title"].as_str().unwrap_or("").into(),
            tag: client["xdgTag"].as_str().map(String::from),
            workspace,
            at: (
                client["at"][0].as_i64().unwrap_or(0),
                client["at"][1].as_i64().unwrap_or(0),
            ),
            focused: client["focusHistoryID"] == 0,
        });
    }
    out
}
