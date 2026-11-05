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
    Tmux,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneHandle {
    WezTerm {
        socket: Option<std::path::PathBuf>,
        gui: Option<i64>,
        window: u64,
        pane: u64,
    },
    Tmux {
        socket: std::path::PathBuf,
        pane: String,
        client: String,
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
            Terminal::Tmux => on_path("tmux"),
        }
    }

    pub async fn panes(self, windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
        match self {
            Terminal::WezTerm => wezterm_panes(windows).await,
            Terminal::Tmux => tmux_panes().await,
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
            (
                Terminal::Tmux,
                PaneHandle::Tmux {
                    socket,
                    pane,
                    client,
                },
            ) => {
                tmux(
                    socket,
                    &[
                        "select-window",
                        "-t",
                        pane,
                        ";",
                        "select-pane",
                        "-t",
                        pane,
                        ";",
                        "switch-client",
                        "-c",
                        client,
                        "-t",
                        pane,
                    ],
                )
                .await?;
                Ok(())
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
            (
                Terminal::Tmux,
                PaneHandle::Tmux {
                    socket,
                    pane,
                    client,
                },
            ) => {
                let out = tmux(
                    socket,
                    &[
                        "display-message",
                        "-p",
                        "-c",
                        client,
                        "-t",
                        pane,
                        "#{pane_active}#{window_active}#{==:#{client_session},#{session_name}}",
                    ],
                )
                .await?;
                Ok(out.trim_ascii() == b"111")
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

const TMUX_PANE_FORMAT: &str = "#{pane_id}\t#{pane_tty}\t#{session_id}\t#{window_index}\t#{pane_active}\t#{window_active}\t#{pane_left}\t#{pane_top}\t#{pane_title}";
const TMUX_CLIENT_FORMAT: &str = "#{client_tty}\t#{session_id}\t#{client_flags}";
const TMUX_MAX_SOCKETS: usize = 8;

pub async fn tmux(socket: &std::path::Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("tmux");
    cmd.arg("-S").arg(socket).args(args);
    output(cmd).await
}

pub async fn tmux_panes_for(socket: &std::path::Path) -> io::Result<Vec<Pane>> {
    let (panes, clients) = tokio::join!(
        tmux(socket, &["list-panes", "-a", "-F", TMUX_PANE_FORMAT]),
        tmux(socket, &["list-clients", "-F", TMUX_CLIENT_FORMAT])
    );
    let panes = String::from_utf8(panes?).map_err(io::Error::other)?;
    let clients = String::from_utf8(clients?).map_err(io::Error::other)?;
    parse_tmux_panes(&panes, &clients, socket)
}

async fn tmux_panes() -> io::Result<Vec<Pane>> {
    let sockets = tokio::task::spawn_blocking(tmux_sockets)
        .await
        .map_err(io::Error::other)?;
    let mut tasks = tokio::task::JoinSet::new();
    for socket in sockets {
        tasks.spawn(async move { tmux_panes_for(&socket).await });
    }
    let mut out = Vec::new();
    let mut failure = None;
    let mut any = false;
    while let Some(result) = tasks.join_next().await {
        match result {
            Ok(Ok(panes)) => {
                any = true;
                out.extend(panes);
            }
            Ok(Err(e)) => failure = Some(e),
            Err(e) => failure = Some(io::Error::other(e)),
        }
    }
    match failure {
        Some(e) if !any => Err(e),
        _ => Ok(out),
    }
}

pub fn parse_unix_listeners(table: &str) -> std::collections::HashMap<u64, std::path::PathBuf> {
    const LISTENING: u32 = 0x10000;
    let mut out = std::collections::HashMap::new();
    for line in table.lines().skip(1) {
        let mut fields = line.splitn(8, ' ');
        let (Some(flags), Some(inode), Some(path)) = (
            fields.nth(3).and_then(|f| u32::from_str_radix(f, 16).ok()),
            fields.nth(2).and_then(|f| f.parse::<u64>().ok()),
            fields.next(),
        ) else {
            continue;
        };
        if flags & LISTENING == 0 || !path.starts_with('/') {
            continue;
        }
        out.insert(inode, std::path::PathBuf::from(path));
    }
    out
}

fn tmux_sockets() -> Vec<std::path::PathBuf> {
    let Ok(table) = std::fs::read_to_string("/proc/net/unix") else {
        return Vec::new();
    };
    let listeners = parse_unix_listeners(&table);
    let mut out = Vec::new();
    let Ok(all) = procfs::process::all_processes() else {
        return out;
    };
    for process in all.flatten() {
        if !process.stat().is_ok_and(|s| s.comm.starts_with("tmux")) {
            continue;
        }
        let Ok(fds) = process.fd() else {
            continue;
        };
        for fd in fds.flatten() {
            let procfs::process::FDTarget::Socket(inode) = fd.target else {
                continue;
            };
            let Some(path) = listeners.get(&inode) else {
                continue;
            };
            if !out.contains(path) {
                out.push(path.clone());
            }
        }
        if out.len() >= TMUX_MAX_SOCKETS {
            break;
        }
    }
    out.truncate(TMUX_MAX_SOCKETS);
    out
}

pub fn parse_tmux_panes(
    panes: &str,
    clients: &str,
    socket: &std::path::Path,
) -> io::Result<Vec<Pane>> {
    let malformed = || io::Error::other("malformed tmux output");
    let mut hosts: std::collections::HashMap<&str, Vec<(&str, bool)>> =
        std::collections::HashMap::new();
    for line in clients.lines().filter(|l| !l.is_empty()) {
        let mut fields = line.splitn(3, '\t');
        let (Some(tty), Some(session), Some(flags)) = (fields.next(), fields.next(), fields.next())
        else {
            return Err(malformed());
        };
        hosts
            .entry(session)
            .or_default()
            .push((tty, flags.split(',').any(|f| f == "focused")));
    }
    let mut out = Vec::new();
    for line in panes.lines().filter(|l| !l.is_empty()) {
        let mut fields = line.splitn(9, '\t');
        let (
            Some(id),
            Some(tty),
            Some(session),
            Some(window),
            Some(pane_active),
            Some(window_active),
            Some(left),
            Some(top),
            Some(title),
        ) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        )
        else {
            return Err(malformed());
        };
        let (Ok(window), Ok(left), Ok(top)) = (window.parse(), left.parse(), top.parse()) else {
            return Err(malformed());
        };
        if !id.starts_with('%') {
            return Err(malformed());
        }
        let Some(tty) = tty_number(tty) else {
            continue;
        };
        let Some(session_clients) = hosts.get(session) else {
            continue;
        };
        let focused: Vec<_> = session_clients.iter().filter(|c| c.1).collect();
        let client = match (session_clients.as_slice(), focused.as_slice()) {
            ([only], _) => only.0,
            (_, [only]) => only.0,
            _ => continue,
        };
        let Some(host) = tty_number(client) else {
            continue;
        };
        out.push(Pane {
            tty,
            terminal: Terminal::Tmux,
            handle: PaneHandle::Tmux {
                socket: socket.to_path_buf(),
                pane: id.into(),
                client: client.into(),
            },
            window: WindowHint::HostTty(host),
            focused: pane_active == "1" && window_active == "1",
            tab: window,
            col: left,
            row: top,
            title: title.into(),
        });
    }
    Ok(out)
}
