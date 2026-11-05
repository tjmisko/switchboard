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
    Kitty,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneHandle {
    WezTerm {
        socket: Option<std::path::PathBuf>,
        gui: Option<i64>,
        window: u64,
        pane: u64,
    },
    Kitty {
        socket: std::path::PathBuf,
        window: u64,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowHint {
    Tag(String),
    Pid(i32),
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
            Terminal::Kitty => on_path("kitty"),
        }
    }

    pub async fn panes(self, windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
        match self {
            Terminal::WezTerm => wezterm_panes(windows).await,
            Terminal::Kitty => kitty_panes(windows).await,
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
            (Terminal::Kitty, PaneHandle::Kitty { socket, window }) => {
                kitty(socket, &["focus-window", "--match", &format!("id:{window}")]).await?;
                Ok(())
            }
            _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "wrong handle")),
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
            (Terminal::Kitty, PaneHandle::Kitty { socket, window }) => {
                let ls = kitty_ls(socket).await?;
                Ok(kitty_windows(&ls).any(|w| w["id"] == *window && w["is_focused"] == true))
            }
            _ => Err(io::Error::new(io::ErrorKind::InvalidInput, "wrong handle")),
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

pub async fn kitty(socket: &std::path::Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("kitty");
    let mut to = std::ffi::OsString::from("unix:");
    to.push(socket);
    cmd.arg("@").arg("--to").arg(to).args(args);
    output(cmd).await
}

async fn kitty_ls(socket: &std::path::Path) -> io::Result<Value> {
    serde_json::from_slice(&kitty(socket, &["ls"]).await?).map_err(io::Error::other)
}

fn kitty_windows(ls: &Value) -> impl Iterator<Item = &Value> {
    ls.as_array()
        .into_iter()
        .flatten()
        .flat_map(|os| os["tabs"].as_array().into_iter().flatten())
        .flat_map(|tab| tab["windows"].as_array().into_iter().flatten())
}

pub fn parse_kitty_panes(
    ls: &Value,
    kitty_pid: i32,
    socket: &std::path::Path,
    tty_of: &dyn Fn(i32) -> Option<i32>,
) -> Vec<Pane> {
    let mut out = Vec::new();
    for os in ls.as_array().into_iter().flatten() {
        for tab in os["tabs"].as_array().into_iter().flatten() {
            let tab_id = tab["id"].as_u64().unwrap_or(0);
            for (index, win) in tab["windows"].as_array().into_iter().flatten().enumerate() {
                let Some(id) = win["id"].as_u64() else {
                    continue;
                };
                let pids = win["pid"].as_i64().into_iter().chain(
                    win["foreground_processes"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|p| p["pid"].as_i64()),
                );
                let Some(tty) = pids
                    .filter_map(|p| i32::try_from(p).ok())
                    .find_map(tty_of)
                else {
                    continue;
                };
                out.push(Pane {
                    tty,
                    terminal: Terminal::Kitty,
                    handle: PaneHandle::Kitty {
                        socket: socket.to_path_buf(),
                        window: id,
                    },
                    window: WindowHint::Pid(kitty_pid),
                    focused: win["is_focused"] == true,
                    tab: tab_id,
                    col: index as u64,
                    row: 0,
                    title: win["title"].as_str().unwrap_or("").into(),
                });
            }
        }
    }
    out
}

fn process_tty(pid: i32) -> Option<i32> {
    let tty = procfs::process::Process::new(pid).ok()?.stat().ok()?.tty_nr;
    (tty != 0).then_some(tty)
}

fn kitty_sockets(pid: i32) -> Vec<std::path::PathBuf> {
    use procfs::process::FDTarget;
    let mut out = Vec::new();
    if let Ok(process) = procfs::process::Process::new(pid)
        && let Ok(fds) = process.fd()
    {
        let inodes: std::collections::HashSet<u64> = fds
            .flatten()
            .filter_map(|fd| match fd.target {
                FDTarget::Socket(inode) => Some(inode),
                _ => None,
            })
            .collect();
        for entry in procfs::net::unix().into_iter().flatten() {
            if entry.state == procfs::net::UnixState::UNCONNECTED
                && entry.socket_type == 1
                && inodes.contains(&entry.inode)
                && let Some(path) = entry.path
            {
                out.push(path);
            }
            if out.len() >= 4 {
                break;
            }
        }
    }
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let path = std::path::PathBuf::from(runtime).join(format!("omarchy-kitty-{pid}"));
        if !out.contains(&path) && path.exists() {
            out.push(path);
        }
    }
    out
}

async fn kitty_panes(windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
    let mut tasks = tokio::task::JoinSet::new();
    let mut pids = std::collections::HashSet::new();
    for window in windows {
        if !window.class.to_lowercase().contains("kitty") {
            continue;
        }
        let pid = window.pid;
        if !pids.insert(pid) || pids.len() > 16 {
            continue;
        }
        tasks.spawn(async move {
            let sockets = tokio::task::spawn_blocking(move || kitty_sockets(pid))
                .await
                .map_err(io::Error::other)?;
            let mut last = None;
            for socket in sockets {
                match kitty_ls(&socket).await {
                    Ok(ls) => {
                        let socket = socket.clone();
                        return tokio::task::spawn_blocking(move || {
                            parse_kitty_panes(&ls, pid, &socket, &process_tty)
                        })
                        .await
                        .map_err(io::Error::other);
                    }
                    Err(e) => last = Some(e),
                }
            }
            last.map_or(Ok(Vec::new()), Err)
        });
    }
    let mut out = Vec::new();
    let mut error = None;
    let mut any = false;
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(Ok(panes)) => {
                any = true;
                out.extend(panes);
            }
            Ok(Err(e)) => error = Some(e),
            Err(_) => {}
        }
    }
    match error {
        Some(e) if !any => Err(e),
        _ => Ok(out),
    }
}
