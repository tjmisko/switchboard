//! kitty panes, over its remote-control socket.

use super::{OnFailure, Pane, PaneHandle, Spec, Terminal, output};
use crate::route::WindowHint;
use serde_json::Value;
use std::io;

pub(crate) const SPEC: Spec = Spec {
    name: "kitty",
    process: "kitty",
    window_classes: &["kitty"],
    on_failure: OnFailure::Skip,
    raises_own_window: false,
};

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
                let Some(tty) = pids.filter_map(|p| i32::try_from(p).ok()).find_map(tty_of) else {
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

pub fn kitty_socket_candidate(template: Option<&str>, pid: i32) -> Option<std::path::PathBuf> {
    let template = template.filter(|template| !template.is_empty())?;
    Some(std::path::PathBuf::from(
        template.replace("{pid}", &pid.to_string()),
    ))
}

pub fn kitty_apps(stats: &[crate::sys::Stat]) -> impl Iterator<Item = super::TerminalApp> + '_ {
    stats
        .iter()
        .filter(|stat| stat.comm == "kitty")
        .map(|stat| super::TerminalApp {
            pid: stat.pid,
            class: "kitty",
            windows: super::AppWindows::Marked,
        })
}

pub fn kitty_sockets(
    stats: &[crate::sys::Stat],
    pid: i32,
    environ: impl Fn(i32) -> Option<Vec<u8>>,
    template: Option<&str>,
) -> Vec<std::path::PathBuf> {
    // kitty gives each window's process `KITTY_LISTEN_ON=unix:PATH` when remote control is on.
    let mut out: Vec<std::path::PathBuf> =
        crate::sys::child_var(stats, pid, "KITTY_LISTEN_ON", environ)
            .and_then(|to| Some(to.strip_prefix("unix:")?.into()))
            .into_iter()
            .collect();
    if let Some(path) = kitty_socket_candidate(template, pid)
        && !out.contains(&path)
        && path.exists()
    {
        out.push(path);
    }
    out
}

pub(super) async fn kitty_panes(windows: &[crate::wm::Window]) -> io::Result<Vec<Pane>> {
    let mut tasks = tokio::task::JoinSet::new();
    let mut pids = std::collections::HashSet::new();
    for window in windows {
        if !Terminal::Kitty.owns_window(&window.class) {
            continue;
        }
        let pid = window.pid;
        if !pids.insert(pid) || pids.len() > 16 {
            continue;
        }
        tasks.spawn(async move {
            let sockets = tokio::task::spawn_blocking(move || {
                let stats = crate::sys::recent(crate::sys::RECENT);
                let template = std::env::var("SWITCHBOARD_KITTY_SOCKET").ok();
                kitty_sockets(&stats, pid, crate::sys::environ, template.as_deref())
            })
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
