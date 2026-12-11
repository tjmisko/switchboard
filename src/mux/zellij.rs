//! zellij panes, routed through the tty of the client attached to their session.

use crate::{
    mux::ss::{SockState, UnixSocket},
    route::WindowHint,
    sys::Stat,
    terminal::{OnFailure, Pane, PaneHandle, Spec, Terminal, command},
};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

pub(crate) const SPEC: Spec = Spec {
    name: "zellij",
    process: "zellij",
    window_classes: &[],
    on_failure: OnFailure::KeepLastGood,
    raises_own_window: false,
};

const MAX_SESSIONS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZellijProc {
    pub pid: i32,
    pub tty: i32,
    pub server: Option<PathBuf>,
    pub one_shot: bool,
    pub sockets: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub name: String,
    pub socket: PathBuf,
    pub panes: Vec<(u32, i32)>,
    pub host_tty: Option<i32>,
}

pub fn server_socket(cmdline: &[String]) -> Option<PathBuf> {
    let at = cmdline.iter().position(|arg| arg == "--server")?;
    cmdline.get(at + 1).map(PathBuf::from)
}

const ONE_SHOT: &[&str] = &["action", "ac", "run", "r", "edit", "e", "pipe", "plugin"];

const VALUE_FLAGS: &[&str] = &[
    "-s",
    "--session",
    "-c",
    "--config",
    "--config-dir",
    "-l",
    "--layout",
    "--data-dir",
    "--max-panes",
    "--server",
];

pub fn is_one_shot(cmdline: &[String]) -> bool {
    let mut args = cmdline.iter().skip(1);
    while let Some(arg) = args.next() {
        if VALUE_FLAGS.contains(&arg.as_str()) {
            args.next();
            continue;
        }
        if arg.starts_with('-') {
            continue;
        }
        return ONE_SHOT.contains(&arg.as_str());
    }
    false
}

fn env_var<'a>(environ: &'a [u8], name: &str) -> Option<&'a str> {
    environ.split(|b| *b == 0).find_map(|entry| {
        let value = entry.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
        std::str::from_utf8(value).ok()
    })
}

pub fn sessions(
    procs: &[ZellijProc],
    stats: &[Stat],
    environ: impl Fn(i32) -> Option<Vec<u8>>,
    sockets: &[UnixSocket],
) -> Vec<Session> {
    let names: HashMap<u64, &str> = sockets
        .iter()
        .filter(|s| !s.name.is_empty())
        .map(|s| (s.inode, s.name.as_str()))
        .collect();
    let peers: HashMap<u64, u64> = sockets
        .iter()
        .filter(|s| s.state == SockState::Estab && s.peer != 0)
        .map(|s| (s.inode, s.peer))
        .collect();
    let attached_to = |client: &ZellijProc, socket: &Path| {
        client.sockets.iter().any(|inode| {
            peers
                .get(inode)
                .and_then(|peer| names.get(peer))
                .is_some_and(|name| Path::new(name) == socket)
        })
    };
    let mut out = Vec::new();
    for server in procs {
        let Some(socket) = &server.server else {
            continue;
        };
        let Some(name) = socket.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let mut panes = Vec::new();
        for child in stats.iter().filter(|s| s.ppid == server.pid && s.tty != 0) {
            let Some(env) = environ(child.pid) else {
                continue;
            };
            let Some(id) = env_var(&env, "ZELLIJ_PANE_ID").and_then(|id| id.parse().ok()) else {
                continue;
            };
            panes.push((id, child.tty));
        }
        if panes.is_empty() {
            continue;
        }
        panes.sort_unstable();
        // A client running in one of the session's own panes is a `zellij action`, not a host.
        let mut hosts: Vec<i32> = procs
            .iter()
            .filter(|c| c.server.is_none() && !c.one_shot && c.tty != 0)
            .filter(|c| !panes.iter().any(|(_, tty)| *tty == c.tty))
            .filter(|c| attached_to(c, socket))
            .map(|c| c.tty)
            .collect();
        hosts.sort_unstable();
        hosts.dedup();
        out.push(Session {
            name: name.to_string(),
            socket: socket.clone(),
            panes,
            host_tty: match hosts[..] {
                [only] => Some(only),
                _ => None,
            },
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn routable(sessions: Vec<Session>) -> Vec<Session> {
    sessions
        .into_iter()
        .filter(|s| s.host_tty.is_some())
        .take(MAX_SESSIONS)
        .collect()
}

pub fn parse_clients(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|line| {
            line.split_whitespace()
                .nth(1)?
                .strip_prefix("terminal_")?
                .parse()
                .ok()
        })
        .collect()
}

pub fn build_panes(session: &Session, focused: &[u32]) -> Vec<Pane> {
    let Some(host) = session.host_tty else {
        return Vec::new();
    };
    session
        .panes
        .iter()
        .map(|(id, tty)| Pane {
            tty: *tty,
            terminal: Terminal::Zellij,
            handle: PaneHandle::Zellij {
                session: session.name.clone(),
                pane: *id,
            },
            window: WindowHint::HostTty(host),
            focused: focused.contains(id),
            tab: 0,
            col: 0,
            row: 0,
            title: String::new(),
        })
        .collect()
}

async fn action(session: &str, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut argv = vec!["--session", session, "action"];
    argv.extend_from_slice(args);
    command("zellij", &argv).await
}

async fn focused_panes(session: &str) -> io::Result<Vec<u32>> {
    let out = action(session, &["list-clients"]).await?;
    Ok(parse_clients(&String::from_utf8_lossy(&out)))
}

fn processes() -> (Vec<ZellijProc>, std::sync::Arc<[Stat]>) {
    use crate::sys;
    let stats = sys::recent(sys::RECENT);
    let procs = stats
        .iter()
        .filter(|stat| stat.comm == "zellij")
        .map(|stat| {
            let argv = sys::cmdline(stat.pid).unwrap_or_default();
            ZellijProc {
                pid: stat.pid,
                tty: stat.tty,
                server: server_socket(&argv),
                one_shot: is_one_shot(&argv),
                sockets: sys::linux::socket_inodes(stat.pid).into_iter().collect(),
            }
        })
        .collect();
    (procs, stats)
}

pub async fn panes() -> io::Result<Vec<Pane>> {
    let (procs, stats) = tokio::task::spawn_blocking(processes)
        .await
        .map_err(io::Error::other)?;
    if procs.iter().all(|p| p.server.is_none()) {
        return Ok(Vec::new());
    }
    let table = crate::mux::ss::table().await?;
    let sessions =
        tokio::task::spawn_blocking(move || sessions(&procs, &stats, crate::sys::environ, &table))
            .await
            .map_err(io::Error::other)?;
    Ok(session_panes(routable(sessions)).await)
}

// A session the CLI cannot reach, such as one from another zellij version, is skipped alone.
pub async fn session_panes(sessions: Vec<Session>) -> Vec<Pane> {
    let mut tasks = tokio::task::JoinSet::new();
    for session in sessions {
        tasks.spawn(async move {
            let focused = focused_panes(&session.name).await.ok()?;
            Some(build_panes(&session, &focused))
        });
    }
    let mut out = Vec::new();
    while let Some(result) = tasks.join_next().await {
        if let Ok(Some(panes)) = result {
            out.extend(panes);
        }
    }
    out
}

pub async fn focus(session: &str, pane: u32) -> io::Result<()> {
    action(session, &["focus-pane-id", &format!("terminal_{pane}")]).await?;
    Ok(())
}

pub async fn is_focused(session: &str, pane: u32) -> io::Result<bool> {
    Ok(focused_panes(session).await?.contains(&pane))
}
