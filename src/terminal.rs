use serde_json::Value;
use std::{io, time::Duration};

pub async fn command(program: &str, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args);
    output(cmd).await
}

async fn output(mut cmd: tokio::process::Command) -> io::Result<Vec<u8>> {
    cmd.kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_millis(750), cmd.output()).await??;
    if !out.status.success() {
        return Err(io::Error::other("desktop command failed"));
    }
    Ok(out.stdout)
}

pub async fn panes() -> io::Result<Value> {
    panes_for(None).await
}

pub async fn wezterm(socket: Option<&std::path::Path>, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("wezterm");
    cmd.args(["cli", "--no-auto-start"]).args(args);
    if let Some(socket) = socket {
        cmd.env("WEZTERM_UNIX_SOCKET", socket);
    }
    output(cmd).await
}

pub async fn panes_for(socket: Option<&std::path::Path>) -> io::Result<Value> {
    serde_json::from_slice(&wezterm(socket, &["list", "--format", "json"]).await?)
        .map_err(io::Error::other)
}

pub fn tty_number(path: &str) -> Option<i32> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(path).ok()?.rdev();
    Some(dev as i32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    WezTerm,
    Herdr,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneHandle {
    WezTerm {
        socket: Option<std::path::PathBuf>,
        gui: Option<i64>,
        window: u64,
        pane: u64,
    },
    Herdr {
        socket: std::path::PathBuf,
        pane: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowHint {
    Tag(String),
    Pid(i32),
    HostTty(i32),
}

#[derive(Clone, Debug)]
pub struct Pane {
    pub tty: i32,
    pub terminal: Terminal,
    pub handle: PaneHandle,
    pub window: WindowHint,
    pub focused: bool,
    pub tab: u64,
    pub col: u64,
    pub row: u64,
    pub title: String,
}

impl Terminal {
    pub fn available(self) -> bool {
        match self {
            Terminal::WezTerm => on_path("wezterm"),
            Terminal::Herdr => on_path("herdr") && crate::herdr::running(),
        }
    }

    pub async fn panes(self, windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
        match self {
            Terminal::WezTerm => wezterm_panes(windows).await,
            Terminal::Herdr => Ok(crate::herdr::scan().await?.panes),
        }
    }

    pub async fn activate(self, handle: &PaneHandle) -> io::Result<()> {
        match (self, handle) {
            (
                Terminal::WezTerm,
                PaneHandle::WezTerm {
                    socket, pane: id, ..
                },
            ) => {
                wezterm(
                    socket.as_deref(),
                    &["activate-pane", "--pane-id", &id.to_string()],
                )
                .await?;
                Ok(())
            }
            (Terminal::Herdr, PaneHandle::Herdr { socket, pane }) => {
                crate::herdr::focus(socket, pane).await
            }
            _ => Err(io::Error::other("pane handle does not match terminal")),
        }
    }

    pub async fn is_active(self, handle: &PaneHandle) -> io::Result<bool> {
        match (self, handle) {
            (
                Terminal::WezTerm,
                PaneHandle::WezTerm {
                    socket,
                    window,
                    pane: id,
                    ..
                },
            ) => {
                let panes = panes_for(socket.as_deref()).await?;
                Ok(panes.as_array().is_some_and(|ps| {
                    ps.iter().any(|p| {
                        p["pane_id"] == *id && p["window_id"] == *window && p["is_active"] == true
                    })
                }))
            }
            (Terminal::Herdr, PaneHandle::Herdr { socket, pane }) => {
                crate::herdr::is_focused(socket, pane).await
            }
            _ => Err(io::Error::other("pane handle does not match terminal")),
        }
    }
}

fn on_path(program: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|dir| {
            std::fs::metadata(dir.join(program))
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
    })
}

pub fn parse_wezterm_panes(
    list: &Value,
    gui: Option<i64>,
    socket: Option<&std::path::Path>,
    focused_pane: Option<u64>,
) -> Vec<Pane> {
    let mut out = Vec::new();
    for pane in list.as_array().into_iter().flatten() {
        let (Some(tty), Some(id), Some(window)) = (
            pane["tty_name"].as_str(),
            pane["pane_id"].as_u64(),
            pane["window_id"].as_u64(),
        ) else {
            continue;
        };
        let Some(tty) = tty_number(tty) else {
            continue;
        };
        let tag = match gui {
            Some(gui) => format!("[sbw:{gui}:{window}]"),
            None => format!("[sbw:*:{window}]"),
        };
        out.push(Pane {
            tty,
            terminal: Terminal::WezTerm,
            handle: PaneHandle::WezTerm {
                socket: socket.map(std::path::Path::to_path_buf),
                gui,
                window,
                pane: id,
            },
            window: WindowHint::Tag(tag),
            focused: match focused_pane {
                Some(focused) => id == focused,
                None => pane["is_active"] == true,
            },
            tab: pane["tab_id"].as_u64().unwrap_or(0),
            col: pane["left_col"].as_u64().unwrap_or(0),
            row: pane["top_row"].as_u64().unwrap_or(0),
            title: pane["title"].as_str().unwrap_or("").into(),
        });
    }
    out
}

async fn wezterm_panes(windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
    use std::path::{Path, PathBuf};
    let base = std::env::var_os("WEZTERM_UNIX_SOCKET")
        .map(PathBuf::from)
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .or_else(|| std::env::var_os("XDG_RUNTIME_DIR").map(|p| PathBuf::from(p).join("wezterm")));
    let mut tasks = tokio::task::JoinSet::new();
    let mut pids = std::collections::HashSet::new();
    for window in windows {
        if !window.class.to_lowercase().contains("wezterm") {
            continue;
        }
        let pid = i64::from(window.pid);
        if !pids.insert(pid) || pids.len() > 16 {
            continue;
        }
        let socket = base
            .as_ref()
            .map(|base| base.join(format!("gui-sock-{pid}")));
        tasks.spawn(async move {
            let (list, clients) = tokio::join!(
                panes_for(socket.as_deref()),
                wezterm(socket.as_deref(), &["list-clients", "--format", "json"])
            );
            let focused_pane = clients
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
                .and_then(|cs| {
                    cs.as_array()?
                        .iter()
                        .find(|c| c["pid"].as_i64() == Some(pid))?["focused_pane_id"]
                        .as_u64()
                });
            list.map(|list| parse_wezterm_panes(&list, Some(pid), socket.as_deref(), focused_pane))
        });
    }
    let mut out = Vec::new();
    let mut any = false;
    while let Some(result) = tasks.join_next().await {
        if let Ok(Ok(panes)) = result {
            any = true;
            out.extend(panes);
        }
    }
    if !any {
        out.extend(parse_wezterm_panes(&panes().await?, None, None, None));
    }
    Ok(out)
}
