//! WezTerm panes, from its CLI, matched to windows by title marker.

use super::{OnFailure, Pane, PaneHandle, Spec, Terminal, last_good_panes, spawn, tty_number};
use crate::route::{Route, WindowHint};
use serde_json::Value;
use std::collections::HashMap;
use std::io;

pub(crate) const SPEC: Spec = Spec {
    name: "wezterm",
    process: "wezterm-gui",
    window_classes: &["wezterm"],
    on_failure: OnFailure::FailRefresh,
    raises_own_window: false,
};

impl Route {
    pub fn wezterm_ids(&self) -> Option<(Option<i64>, u64, u64)> {
        self.chain.iter().find_map(|pane| match &pane.handle {
            PaneHandle::WezTerm {
                gui, window, pane, ..
            } => Some((*gui, *window, *pane)),
            _ => None,
        })
    }
}

/// `Marker` is the `[sbw:GUI:WINDOW]` tag at the end of a WezTerm window title.
/// It names the GUI process and the mux window, so a pane can be matched to
/// its window. `*` leaves a part unset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Marker {
    pub gui: Option<i64>,
    pub window: Option<u64>,
}

impl Marker {
    pub fn parse(text: &str) -> Option<Marker> {
        let (gui, window) = text
            .strip_prefix("[sbw:")?
            .strip_suffix(']')?
            .split_once(':')?;
        Some(Marker {
            gui: Self::number(gui)?,
            window: Self::number(window)?,
        })
    }

    fn number<T: std::str::FromStr>(text: &str) -> Option<Option<T>> {
        if text == "*" {
            return Some(None);
        }
        if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        text.parse().ok().map(Some)
    }

    /// The trailing `[sbw:GUI:WINDOW]` of a window title, if it has one.
    pub fn trailing(title: &str) -> Option<Marker> {
        let title = title.trim_end();
        let marker = Marker::parse(&title[title.rfind("[sbw:")?..])?;
        (marker.gui.is_some() && marker.window.is_some()).then_some(marker)
    }

    pub fn fits(self, carried: Marker, window_pid: i32) -> bool {
        let gui = self.gui.unwrap_or(i64::from(window_pid));
        let (Some(window), Some(carried_window)) = (self.window, carried.window) else {
            return false;
        };
        carried.gui == Some(gui) && window == carried_window
    }

    pub(crate) fn stands_for_app(self, window_pid: i32) -> bool {
        self.gui == Some(i64::from(window_pid))
    }
}

impl std::fmt::Display for Marker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[sbw:")?;
        match self.gui {
            Some(gui) => write!(f, "{gui}")?,
            None => f.write_str("*")?,
        }
        f.write_str(":")?;
        match self.window {
            Some(window) => write!(f, "{window}")?,
            None => f.write_str("*")?,
        }
        f.write_str("]")
    }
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
    // A killed `wezterm cli` leaves the GUI writing to a closed socket; let it finish.
    spawn(cmd, &crate::counters::SPAWNS_WEZTERM).await
}

pub async fn panes_for(socket: Option<&std::path::Path>) -> io::Result<Value> {
    serde_json::from_slice(&wezterm(socket, &["list", "--format", "json"]).await?)
        .map_err(io::Error::other)
}

pub fn parse_wezterm_panes(
    list: &Value,
    gui: Option<i64>,
    socket: Option<&std::path::Path>,
    focused_pane: Option<u64>,
) -> Vec<Pane> {
    let mut out = Vec::new();
    // `wezterm cli list` and the Lua integration list a window's tabs in their bar
    // order, so a tab's position is the order its id first appears in its window.
    let mut tab_positions: HashMap<(u64, u64), u64> = HashMap::new();
    let mut tabs_per_window: HashMap<u64, u64> = HashMap::new();
    for pane in list.as_array().into_iter().flatten() {
        let Some(window) = pane["window_id"].as_u64() else {
            continue;
        };
        // Counted before a pane is skipped, so a tab without a tty keeps its place.
        let tab_id = pane["tab_id"].as_u64().unwrap_or(0);
        let tab = *tab_positions.entry((window, tab_id)).or_insert_with(|| {
            let count = tabs_per_window.entry(window).or_insert(0);
            *count += 1;
            *count
        });
        let (Some(tty), Some(id)) = (pane["tty_name"].as_str(), pane["pane_id"].as_u64()) else {
            continue;
        };
        let Some(tty) = tty_number(tty) else {
            continue;
        };
        let marker = Marker {
            gui,
            window: Some(window),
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
            window: WindowHint::Marker(marker),
            focused: match focused_pane {
                Some(focused) => id == focused,
                None => pane["is_active"] == true,
            },
            tab,
            col: pane["left_col"].as_u64().unwrap_or(0),
            row: pane["top_row"].as_u64().unwrap_or(0),
            title: pane["title"].as_str().unwrap_or("").into(),
        });
    }
    out
}

/// The pane that has the keyboard in GUI `gui`, as its client reports it. Unlike a
/// pane's `is_active`, which each mux window has one of, this names one pane per GUI.
pub async fn gui_focused_pane(
    socket: Option<&std::path::Path>,
    gui: i64,
) -> io::Result<Option<u64>> {
    let clients = wezterm(socket, &["list-clients", "--format", "json"]).await?;
    let clients: Value = serde_json::from_slice(&clients).map_err(io::Error::other)?;
    Ok(clients.as_array().and_then(|cs| {
        cs.iter().find(|c| c["pid"].as_i64() == Some(gui))?["focused_pane_id"].as_u64()
    }))
}

pub fn wezterm_socket_dir() -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};
    std::env::var_os("WEZTERM_UNIX_SOCKET")
        .map(PathBuf::from)
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .or_else(default_socket_dir)
}

/// Where WezTerm keeps its `gui-sock-PID` sockets when `WEZTERM_UNIX_SOCKET` is unset.
fn default_socket_dir() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "linux")]
    return Some(std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("wezterm"));
    // macOS and Windows keep them under the home directory.
    // WINDOWS-TODO(W4): confirm the directory against a WezTerm GUI on Windows.
    #[cfg(not(target_os = "linux"))]
    return Some(crate::sys::home_dir()?.join(".local/share/wezterm"));
}

#[cfg(target_os = "macos")]
pub fn marked_apps(dir: &std::path::Path, alive: impl Fn(i32) -> bool) -> Vec<super::TerminalApp> {
    let mut pids: Vec<i32> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            entry
                .file_name()
                .to_str()?
                .strip_prefix("gui-sock-")?
                .parse()
                .ok()
        })
        .filter(|pid| *pid > 0 && alive(*pid))
        .collect();
    pids.sort_unstable();
    pids.into_iter()
        .map(|pid| super::TerminalApp {
            pid,
            class: "wezterm",
            windows: super::AppWindows::Marked,
        })
        .collect()
}

/// The pane list the Lua integration wrote for GUI `gui`, and its focused pane.
fn published_panes(gui: i64) -> Option<(Value, Option<u64>)> {
    let path = crate::config::runtime_dir().join(format!("wezterm-panes-{gui}.json"));
    let mut doc: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    let focused = doc["focused"].as_u64();
    let panes = doc.get_mut("panes")?.take();
    // An empty table encodes as `{}`.
    let panes = if panes.is_object() {
        Value::Array(Vec::new())
    } else {
        panes
    };
    panes.is_array().then_some((panes, focused))
}

// WINDOWS-TODO(W4): a pane's tty is a pty name WezTerm reports; on Windows key the
// pane by its root process instead (see `Stat::tty`), and join its window by the
// `[sbw:GUI:WINDOW]` title marker on the HWND's title.
pub(super) async fn wezterm_panes(windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
    let base = wezterm_socket_dir();
    let mut tasks = tokio::task::JoinSet::new();
    let mut pids = std::collections::HashSet::new();
    for window in windows {
        if !Terminal::WezTerm.owns_window(&window.class) {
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
            if let Some((list, focused_pane)) = published_panes(pid) {
                crate::counters::add(&crate::counters::WEZTERM_PUSHED, 1);
                let panes = parse_wezterm_panes(&list, Some(pid), socket.as_deref(), focused_pane);
                return last_good_panes(&format!("wezterm:{pid}"), Ok(panes));
            }
            let (list, focused_pane) = tokio::join!(
                panes_for(socket.as_deref()),
                gui_focused_pane(socket.as_deref(), pid)
            );
            let focused_pane = focused_pane.ok().flatten();
            let panes = list
                .map(|list| parse_wezterm_panes(&list, Some(pid), socket.as_deref(), focused_pane));
            last_good_panes(&format!("wezterm:{pid}"), panes)
        });
    }
    let mut out = Vec::new();
    let mut any = false;
    while let Some(result) = tasks.join_next().await {
        if let Ok(Some(panes)) = result {
            any = true;
            out.extend(panes);
        }
    }
    if !any {
        out.extend(parse_wezterm_panes(&panes().await?, None, None, None));
    }
    Ok(out)
}
