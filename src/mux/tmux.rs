//! tmux panes and clients, over its socket.

use crate::{
    route::WindowHint,
    terminal::{OnFailure, Pane, PaneHandle, Spec, Terminal, output, tty_number},
};
use std::io;

pub(crate) const SPEC: Spec = Spec {
    name: "tmux",
    process: "tmux",
    window_classes: &[],
    on_failure: OnFailure::KeepLastGood,
    raises_own_window: false,
};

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

pub(crate) async fn tmux_panes() -> io::Result<Vec<Pane>> {
    let sockets = tokio::task::spawn_blocking(|| {
        let stats = crate::sys::recent(crate::sys::RECENT);
        tmux_sockets(&stats, crate::sys::environ, tmux_socket_dir().as_deref())
    })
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

fn tmux_socket_dir() -> Option<std::path::PathBuf> {
    let uid = crate::sys::uid(std::process::id() as i32)?;
    let base = std::env::var_os("TMUX_TMPDIR").filter(|dir| !dir.is_empty());
    Some(
        std::path::PathBuf::from(base.unwrap_or_else(|| "/tmp".into())).join(format!("tmux-{uid}")),
    )
}

pub fn tmux_sockets(
    stats: &[crate::sys::Stat],
    environ: impl Fn(i32) -> Option<Vec<u8>>,
    default_dir: Option<&std::path::Path>,
) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    let mut running = false;
    // A pane's process is a child of its server and carries `TMUX=socket,pid,session`.
    for stat in stats.iter().filter(|stat| stat.comm.starts_with("tmux")) {
        running = true;
        let socket = crate::sys::child_var(stats, stat.pid, "TMUX", &environ)
            .and_then(|tmux| Some(std::path::PathBuf::from(tmux.rsplitn(3, ',').nth(2)?)));
        if let Some(socket) = socket
            && !out.contains(&socket)
        {
            out.push(socket);
        }
    }
    if let Some(dir) = default_dir
        && running
        && out.is_empty()
    {
        out.extend(
            std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter(|entry| {
                    entry
                        .file_type()
                        .is_ok_and(|kind| crate::sys::is_socket(&kind))
                })
                .map(|entry| entry.path()),
        );
        out.sort();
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
