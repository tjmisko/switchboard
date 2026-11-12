use super::{Pane, PaneHandle, Terminal, output, tty_number};
use crate::route::WindowHint;
use serde_json::Value;
use std::{io, time::Duration};

pub async fn kitty(socket: &std::path::Path, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("kitty");
    let mut to = std::ffi::OsString::from("unix:");
    to.push(socket);
    cmd.arg("@").arg("--to").arg(to).args(args);
    output(cmd).await
}

pub(super) async fn kitty_ls(socket: &std::path::Path) -> io::Result<Value> {
    serde_json::from_slice(&kitty(socket, &["ls"]).await?).map_err(io::Error::other)
}

pub(super) fn kitty_windows(ls: &Value) -> impl Iterator<Item = &Value> {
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
    let tty = crate::sys::stat(pid).ok()??.tty;
    (tty != 0).then_some(tty)
}

fn kitty_sockets(pid: i32) -> Vec<std::path::PathBuf> {
    let mut out = crate::sys::linux::listening_unix_paths(pid);
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR") {
        let path = std::path::PathBuf::from(runtime).join(format!("omarchy-kitty-{pid}"));
        if !out.contains(&path) && path.exists() {
            out.push(path);
        }
    }
    out
}

pub(super) async fn kitty_panes(windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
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

pub(super) async fn tmux_panes() -> io::Result<Vec<Pane>> {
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

const PTMX: &str = "/dev/ptmx";
const SCAN_TTL: Duration = Duration::from_millis(250);
const MAX_FDS: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PtyScan {
    pub ptys: Vec<u32>,
    pub tag: Option<String>,
}

pub fn parse_tty_index(fdinfo: &str) -> Option<u32> {
    fdinfo
        .lines()
        .find_map(|line| line.strip_prefix("tty-index:"))?
        .trim()
        .parse()
        .ok()
}

pub fn pts_number(index: u32) -> i32 {
    let major = 136 + index / 256;
    let minor = index % 256;
    ((major << 8) | minor) as i32
}

pub fn parse_toplevel_tag(cmdline: &[u8]) -> Option<String> {
    let mut args = cmdline.split(|b| *b == 0).map(String::from_utf8_lossy);
    let mut tag = None;
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--toplevel-tag=") {
            tag = Some(value.to_string());
        } else if arg == "--toplevel-tag" {
            tag = args.next().map(|value| value.into_owned());
        }
    }
    tag.filter(|tag| !tag.is_empty())
}

pub fn scan_pty_owner(proc_root: &std::path::Path, pid: i32) -> PtyScan {
    let base = proc_root.join(pid.to_string());
    let mut ptys = Vec::new();
    if let Ok(entries) = std::fs::read_dir(base.join("fd")) {
        for entry in entries.flatten().take(MAX_FDS) {
            let is_master = std::fs::read_link(entry.path())
                .is_ok_and(|target| target == std::path::Path::new(PTMX));
            if !is_master {
                continue;
            }
            let info = std::fs::read_to_string(base.join("fdinfo").join(entry.file_name()));
            if let Some(index) = info.ok().as_deref().and_then(parse_tty_index) {
                ptys.push(index);
            }
        }
    }
    ptys.sort_unstable();
    ptys.dedup();
    let tag = std::fs::read(base.join("cmdline"))
        .ok()
        .and_then(|bytes| parse_toplevel_tag(&bytes));
    PtyScan { ptys, tag }
}

pub(super) fn cached_scan(pid: i32) -> PtyScan {
    use std::{
        collections::HashMap,
        sync::{Mutex, OnceLock},
        time::Instant,
    };
    static CACHE: OnceLock<Mutex<HashMap<i32, (Instant, PtyScan)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, scan)) = cache.get(&pid)
        && at.elapsed() < SCAN_TTL
    {
        return scan.clone();
    }
    let scan = crate::sys::linux::proc_root()
        .map(|root| scan_pty_owner(root, pid))
        .unwrap_or_default();
    cache.retain(|_, (at, _)| at.elapsed() < SCAN_TTL);
    cache.insert(pid, (Instant::now(), scan.clone()));
    scan
}

fn owns_window(terminal: Terminal, class: &str) -> bool {
    let class = class.to_lowercase();
    match terminal {
        Terminal::Foot => class == "foot" || class == "footclient",
        Terminal::Alacritty => class == "alacritty",
        Terminal::WezTerm | Terminal::Kitty | Terminal::Tmux | Terminal::Herdr => false,
    }
}

pub fn pty_owner_panes(
    terminal: Terminal,
    windows: &[crate::wm::Window],
    scan: impl Fn(i32) -> PtyScan,
) -> Vec<Pane> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for window in windows {
        if !owns_window(terminal, &window.class) || !seen.insert(window.pid) {
            continue;
        }
        let mine: Vec<_> = windows.iter().filter(|w| w.pid == window.pid).collect();
        let [only] = mine.as_slice() else {
            continue;
        };
        let PtyScan { ptys, tag } = scan(window.pid);
        let [index] = ptys.as_slice() else {
            continue;
        };
        let hint = match tag {
            Some(tag) if terminal == Terminal::Foot && only.tag.as_deref() == Some(&tag) => {
                WindowHint::Tag(tag)
            }
            _ => WindowHint::Pid(window.pid),
        };
        out.push(Pane {
            tty: pts_number(*index),
            terminal,
            handle: PaneHandle::Window,
            window: hint,
            focused: true,
            tab: 0,
            col: 0,
            row: 0,
            title: only.title.clone(),
        });
    }
    out
}
pub use crate::sys::linux::parse_unix_listeners;

fn tmux_sockets() -> Vec<std::path::PathBuf> {
    let Some(root) = crate::sys::linux::proc_root() else {
        return Vec::new();
    };
    let Ok(table) = std::fs::read_to_string(root.join("net/unix")) else {
        return Vec::new();
    };
    let listeners = parse_unix_listeners(&table);
    let mut out = Vec::new();
    for stat in crate::sys::processes() {
        if !stat.comm.starts_with("tmux") {
            continue;
        }
        let mut inodes: Vec<u64> = crate::sys::linux::socket_inodes(stat.pid).into_iter().collect();
        inodes.sort_unstable();
        for inode in inodes {
            if let Some(path) = listeners.get(&inode)
                && !out.contains(path)
            {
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
