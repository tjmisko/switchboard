use serde_json::Value;
use std::io;

/// Placeholder for the window-manager event source. For now it parks forever
/// so the spawned task neither panics nor busy-loops while the real
/// implementation is built out.
pub async fn poll_window_manager(_tx: tokio::sync::mpsc::Sender<crate::events::Event>) {
    std::future::pending::<()>().await;
}

pub async fn watch_layout(changed: std::sync::Arc<tokio::sync::Notify>) {
    use tokio::io::AsyncBufReadExt;
    if Wm::detect() == Wm::X11 {
        return crate::x11::watch_layout(changed).await;
    }
    loop {
        if let Some(path) = event_socket()
            && let Ok(stream) = tokio::net::UnixStream::connect(path).await
        {
            let mut lines = tokio::io::BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let name = line
                    .split_once(">>")
                    .map_or(line.as_str(), |(name, _)| name);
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
                        | "activewindowv2"
                ) {
                    changed.notify_one();
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

fn event_socket() -> Option<std::path::PathBuf> {
    let runtime = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    Some(runtime.join("hypr").join(signature).join(".socket2.sock"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wm {
    Hyprland,
    X11,
    None,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub address: String,
    pub pid: i32,
    pub class: String,
    pub title: String,
    pub tag: Option<String>,
    pub workspace: i64,
    pub at: (i64, i64),
    pub focused: bool,
}

impl Wm {
    pub fn detect() -> Wm {
        if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() {
            return Wm::Hyprland;
        }
        if std::env::var_os("DISPLAY").is_some() {
            return Wm::X11;
        }
        Wm::None
    }

    pub fn available(self) -> bool {
        match self {
            Wm::Hyprland => event_socket().is_some_and(|path| path.exists()),
            Wm::X11 => crate::x11::available(),
            Wm::None => true,
        }
    }

    pub async fn windows(self) -> io::Result<Vec<Window>> {
        match self {
            Wm::Hyprland => {
                let clients = crate::terminal::command("hyprctl", &["-j", "clients"]).await?;
                let clients = serde_json::from_slice(&clients).map_err(io::Error::other)?;
                Ok(parse_hyprland_windows(&clients))
            }
            Wm::X11 => crate::x11::windows().await,
            Wm::None => Ok(Vec::new()),
        }
    }

    pub async fn active_address(self) -> io::Result<Option<String>> {
        match self {
            Wm::Hyprland => {
                let window: Value = serde_json::from_slice(
                    &crate::terminal::command("hyprctl", &["-j", "activewindow"]).await?,
                )
                .map_err(io::Error::other)?;
                Ok(window["address"].as_str().map(String::from))
            }
            Wm::X11 => crate::x11::active_address().await,
            Wm::None => Ok(None),
        }
    }

    pub async fn focus(self, address: &str) -> io::Result<()> {
        match self {
            Wm::Hyprland => focus_hyprland(address).await,
            Wm::X11 => crate::x11::focus(address).await,
            Wm::None => Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported")),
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

async fn focus_hyprland(address: &str) -> std::io::Result<()> {
    let valid = address.strip_prefix("0x").is_some_and(|s| {
        !s.is_empty() && s.len() <= 32 && s.bytes().all(|c| c.is_ascii_hexdigit())
    });
    if !valid {
        return Err(std::io::Error::other("invalid window address"));
    }
    let lua = format!("hl.dispatch(hl.dsp.focus({{ window = \"address:{address}\" }}))");
    if crate::terminal::command("hyprctl", &["eval", &lua])
        .await
        .is_ok()
    {
        return Ok(());
    }
    crate::terminal::command(
        "hyprctl",
        &["dispatch", "focuswindow", &format!("address:{address}")],
    )
    .await?;
    Ok(())
}
