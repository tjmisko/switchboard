//! Herdr desktop app

use crate::{
    route::WindowHint,
    terminal::{OnFailure, Pane, PaneHandle, Spec, Terminal},
};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io,
    path::{Path, PathBuf},
};

pub(crate) const SPEC: Spec = Spec {
    name: "herdr-app",
    process: "herdr-app",
    window_classes: &["herdr-app"],
    on_failure: OnFailure::KeepLastGood,
    raises_own_window: false,
};

#[cfg(unix)]
const CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(750);
#[cfg(unix)]
const MAX_RESPONSE: u64 = 1 << 20;

pub const WORKING: u8 = 1;
pub const IDLE: u8 = 2;
pub const BLOCKED: u8 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppTerminal {
    pub terminal: String,
    pub pane: String,
    pub tab: u64,
    pub status: String,
    pub title: String,
}

#[derive(Clone, Debug, Default)]
pub struct Scan {
    pub panes: Vec<Pane>,
    pub status: HashMap<i32, u8>,
}

pub fn home() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("HERDR_APP_HOME") {
        return Some(home.into());
    }
    Some(crate::sys::home_dir()?.join(".config/herdr-app"))
}

pub fn socket() -> Option<PathBuf> {
    Some(home()?.join("herdr-app.sock"))
}

pub fn parse_response(line: &[u8]) -> io::Result<Value> {
    let response: Value = serde_json::from_slice(line).map_err(io::Error::other)?;
    if let Some(error) = response.get("error").filter(|e| !e.is_null()) {
        return Err(io::Error::other(format!(
            "herdr-app: {}",
            error
                .as_str()
                .map_or_else(|| error.to_string(), String::from)
        )));
    }
    Ok(response)
}

#[cfg(unix)]
pub async fn call(socket: &Path, request: Value) -> io::Result<Value> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    tokio::time::timeout(CALL_TIMEOUT, async {
        let mut stream = tokio::net::UnixStream::connect(socket).await?;
        stream.write_all(format!("{request}\n").as_bytes()).await?;
        let mut line = String::new();
        BufReader::new(stream.take(MAX_RESPONSE))
            .read_line(&mut line)
            .await?;
        parse_response(line.as_bytes())
    })
    .await?
}

/// herdr-app listens on a Unix socket only.
#[cfg(windows)]
pub async fn call(_socket: &Path, _request: Value) -> io::Result<Value> {
    Err(io::ErrorKind::Unsupported.into())
}

pub fn parse_ls(ls: &Value) -> Vec<AppTerminal> {
    let mut out = Vec::new();
    for space in ls["spaces"].as_array().into_iter().flatten() {
        if !space["machine"].is_null() {
            continue;
        }
        for (index, tab) in space["tabs"].as_array().into_iter().flatten().enumerate() {
            for term in tab["terminals"].as_array().into_iter().flatten() {
                let (Some(terminal), Some(pane)) =
                    (term["terminal"].as_str(), term["pane"].as_str())
                else {
                    continue;
                };
                let title = term["name"]
                    .as_str()
                    .or(term["app"].as_str())
                    .or(tab["name"].as_str())
                    .unwrap_or("");
                out.push(AppTerminal {
                    terminal: terminal.into(),
                    pane: pane.into(),
                    tab: index as u64 + 1,
                    status: term["status"].as_str().unwrap_or("").into(),
                    title: title.into(),
                });
            }
        }
    }
    out
}

pub fn focused_pane(status: &Value) -> Option<&str> {
    status["focused_pane"].as_str()
}

pub fn authority(status: &str) -> Option<u8> {
    match status {
        "working" => Some(WORKING),
        "blocked" => Some(BLOCKED),
        "idle" | "done" => Some(IDLE),
        _ => None,
    }
}

pub fn terminal_id(environ: &[u8]) -> Option<String> {
    environ
        .split(|b| *b == 0)
        .find_map(|var| var.strip_prefix(b"HC_TERMINAL_ID="))
        .map(|id| String::from_utf8_lossy(id).into_owned())
}

pub fn app_pid() -> Option<i32> {
    crate::sys::recent(crate::sys::RECENT)
        .iter()
        .find(|stat| stat.comm == "herdr-app")
        .map(|stat| stat.pid)
}

pub fn running() -> bool {
    app_pid().is_some()
}

fn ttys() -> HashMap<String, i32> {
    let procs = crate::sys::recent(crate::sys::RECENT);
    let cores: Vec<i32> = procs
        .iter()
        .filter(|stat| stat.comm == "herdr-core")
        .map(|stat| stat.pid)
        .collect();
    let mut out = HashMap::new();
    for stat in procs
        .iter()
        .filter(|stat| stat.tty != 0 && cores.contains(&stat.ppid))
    {
        if let Some(id) = crate::sys::environ(stat.pid)
            .as_deref()
            .and_then(terminal_id)
        {
            out.insert(id, stat.tty);
        }
    }
    out
}

pub fn build_scan(
    socket: &Path,
    app: i32,
    terminals: Vec<AppTerminal>,
    focused: Option<&str>,
    ttys: &HashMap<String, i32>,
) -> Scan {
    let mut scan = Scan::default();
    for term in terminals {
        let Some(&tty) = ttys.get(&term.terminal) else {
            continue;
        };
        if let Some(status) = authority(&term.status) {
            scan.status.insert(tty, status);
        }
        scan.panes.push(Pane {
            tty,
            terminal: Terminal::HerdrApp,
            focused: focused == Some(term.pane.as_str()),
            handle: PaneHandle::HerdrApp {
                socket: socket.to_path_buf(),
                terminal: term.terminal,
                pane: term.pane,
            },
            window: WindowHint::Pid(app),
            tab: term.tab,
            col: 0,
            row: 0,
            title: term.title,
        });
    }
    scan
}

pub async fn scan() -> io::Result<Scan> {
    let Some(app) = tokio::task::spawn_blocking(app_pid)
        .await
        .map_err(io::Error::other)?
    else {
        return Ok(Scan::default());
    };
    let socket = socket().ok_or_else(|| io::Error::other("herdr-app: no home"))?;
    let ls = call(&socket, json!({"ls": {}})).await?;
    let status = call(&socket, json!({"status": {}})).await?;
    let ttys = tokio::task::spawn_blocking(ttys)
        .await
        .map_err(io::Error::other)?;
    Ok(build_scan(
        &socket,
        app,
        parse_ls(&ls),
        focused_pane(&status),
        &ttys,
    ))
}

pub async fn focus(socket: &Path, terminal: &str, pane: &str) -> io::Result<()> {
    let agent = json!({"do": "agent.focus", "args": {"terminal": terminal}});
    if call(socket, agent).await.is_ok() {
        return Ok(());
    }
    call(socket, json!({"do": "pane.focus", "args": {"pane": pane}})).await?;
    Ok(())
}

pub async fn is_focused(socket: &Path, pane: &str) -> io::Result<bool> {
    let status = call(socket, json!({"status": {}})).await?;
    Ok(focused_pane(&status) == Some(pane))
}
