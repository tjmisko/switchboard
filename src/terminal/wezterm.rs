use super::{OnFailure, Pane, PaneHandle, Spec, Terminal, last_good_panes, output, tty_number};
use crate::route::{Marker, WindowHint};
use serde_json::Value;
use std::io;

pub(crate) const SPEC: Spec = Spec {
    name: "wezterm",
    process: "wezterm-gui",
    window_classes: &["wezterm"],
    on_failure: OnFailure::FailRefresh,
    raises_own_window: false,
};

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
            tab: pane["tab_id"].as_u64().unwrap_or(0),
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
        .or_else(crate::sys::wezterm_socket_dir)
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
