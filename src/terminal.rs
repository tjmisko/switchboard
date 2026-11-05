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
    Foot,
    Alacritty,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaneHandle {
    WezTerm {
        socket: Option<std::path::PathBuf>,
        gui: Option<i64>,
        window: u64,
        pane: u64,
    },
    Window,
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
            Terminal::Foot => on_path("foot"),
            Terminal::Alacritty => on_path("alacritty"),
        }
    }

    pub async fn panes(self, windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
        match self {
            Terminal::WezTerm => wezterm_panes(windows).await,
            Terminal::Foot | Terminal::Alacritty => {
                let windows = windows.to_vec();
                tokio::task::spawn_blocking(move || pty_owner_panes(self, &windows, cached_scan))
                    .await
                    .map_err(io::Error::other)
            }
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
            (_, PaneHandle::Window) => Ok(()),
            _ => Err(io::Error::other("handle does not belong to terminal")),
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
            (_, PaneHandle::Window) => Ok(true),
            _ => Err(io::Error::other("handle does not belong to terminal")),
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

fn cached_scan(pid: i32) -> PtyScan {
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
    let scan = scan_pty_owner(std::path::Path::new("/proc"), pid);
    cache.retain(|_, (at, _)| at.elapsed() < SCAN_TTL);
    cache.insert(pid, (Instant::now(), scan.clone()));
    scan
}

fn owns_window(terminal: Terminal, class: &str) -> bool {
    let class = class.to_lowercase();
    match terminal {
        Terminal::Foot => class == "foot" || class == "footclient",
        Terminal::Alacritty => class == "alacritty",
        Terminal::WezTerm => false,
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
