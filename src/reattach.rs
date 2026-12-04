//! `switchboard attach`: reattaches a remote tmux pane in a new local terminal.

use crate::{announce, federation::RemoteKey, process::ProcessKey};
use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const TMUX_DIRS: &[&str] = &["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"];
const SPAWN_GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, PartialEq, Eq)]
pub struct TmuxPane {
    pub socket: String,
    pub server: i32,
    pub pane: String,
}

fn var<'a>(environ: &'a [u8], name: &str) -> Option<&'a str> {
    environ.split(|b| *b == 0).find_map(|entry| {
        let value = entry.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
        std::str::from_utf8(value).ok()
    })
}

pub fn tmux_pane(environ: &[u8]) -> Option<TmuxPane> {
    let mut parts = var(environ, "TMUX")?.rsplitn(3, ',');
    let _session = parts.next()?;
    let server = parts.next()?.parse().ok().filter(|pid| *pid > 0)?;
    let socket = parts.next()?;
    if !socket.starts_with('/') || socket.chars().any(char::is_control) {
        return None;
    }
    let pane = var(environ, "TMUX_PANE")?;
    let digits = pane.strip_prefix('%')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(TmuxPane {
        socket: socket.to_owned(),
        server,
        pane: pane.to_owned(),
    })
}

pub fn tmux_args(pane: &TmuxPane) -> Vec<String> {
    let p = pane.pane.as_str();
    [
        "-S",
        &pane.socket,
        "select-window",
        "-t",
        p,
        ";",
        "select-pane",
        "-t",
        p,
        ";",
        "attach-session",
        "-t",
        p,
    ]
    .map(str::to_owned)
    .to_vec()
}

pub fn parse_tail(tail: &str) -> Option<ProcessKey> {
    let key = RemoteKey::from_tail("local", tail)?;
    Some(ProcessKey {
        pid: i32::try_from(key.pid).ok()?,
        starttime: key.starttime,
        boot: u128::from_str_radix(&key.boot, 16).ok()?,
    })
}

pub fn reattachable(key: ProcessKey) -> bool {
    crate::process::key_for_pid(key.pid) == Some(key)
        && crate::sys::environ(key.pid)
            .as_deref()
            .and_then(tmux_pane)
            .is_some()
}

pub fn ssh_args(key: &RemoteKey) -> Vec<String> {
    vec![
        "-t".into(),
        "--".into(),
        key.host.clone(),
        format!("~/.local/bin/{}", crate::config::NAME),
        "attach".into(),
        key.tail(),
    ]
}

pub fn bind_value(key: &RemoteKey) -> String {
    format!("{}:{}", key.host, key.tail())
}

pub fn spawn_args(
    terminal: &[String],
    exe: &Path,
    key: &RemoteKey,
) -> Option<(String, Vec<String>)> {
    let (program, lead) = terminal.split_first()?;
    let mut args = lead.to_vec();
    args.push(exe.display().to_string());
    args.push("attach".into());
    args.push(key.selector());
    Some((program.clone(), args))
}

fn find_tmux(server: i32) -> PathBuf {
    let from_server = crate::sys::cmdline(server)
        .and_then(|argv| argv.into_iter().next())
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file());
    if let Some(path) = from_server {
        return path;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(TMUX_DIRS.iter().map(PathBuf::from))
        .map(|dir| dir.join("tmux"))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| PathBuf::from("tmux"))
}

fn attach_here(tail: &str) -> io::Result<()> {
    use std::os::unix::process::CommandExt;
    let host = crate::sys::hostname();
    let key = parse_tail(tail).ok_or_else(|| io::Error::other("attach: malformed session"))?;
    if crate::process::key_for_pid(key.pid) != Some(key) {
        return Err(io::Error::other(format!("{host}: session ended")));
    }
    let pane = crate::sys::environ(key.pid)
        .as_deref()
        .and_then(tmux_pane)
        .ok_or_else(|| io::Error::other(format!("{host}: session is not in tmux")))?;
    let error = std::process::Command::new(find_tmux(pane.server))
        .args(tmux_args(&pane))
        .exec();
    Err(io::Error::other(format!("{host}: tmux: {error}")))
}

fn attach_remote(selector: &str) -> io::Result<()> {
    let key = RemoteKey::from_selector(selector)
        .ok_or_else(|| io::Error::other("attach: malformed selector"))?;
    if let Some(bytes) = announce::user_var(&bind_value(&key)) {
        let mut out = io::stdout();
        let _ = out.write_all(&bytes);
        let _ = out.flush();
    }
    let status = std::process::Command::new("ssh")
        .args(ssh_args(&key))
        .status()?;
    if status.success() {
        return Ok(());
    }
    eprint!(
        "switchboard: could not attach to {}; press Enter to close",
        key.host
    );
    let _ = io::stderr().flush();
    let _ = io::stdin().read_line(&mut String::new());
    Err(io::Error::other(format!("attach to {} failed", key.host)))
}

pub fn cli(target: &str) -> io::Result<()> {
    match target.starts_with("host:") {
        true => attach_remote(target),
        false => attach_here(target),
    }
}

pub async fn spawn(terminal: Vec<String>, key: RemoteKey) -> io::Result<u128> {
    let exe = std::env::current_exe()?;
    let (program, args) = spawn_args(&terminal, &exe, &key)
        .ok_or_else(|| io::Error::other("terminal command is empty"))?;
    let mut child = tokio::process::Command::new(&program)
        .args(&args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .map_err(|e| io::Error::other(format!("{program}: {e}")))?;
    match tokio::time::timeout(SPAWN_GRACE, child.wait()).await {
        Ok(Ok(status)) if !status.success() => {
            Err(io::Error::other(format!("{program} exited with {status}")))
        }
        Ok(result) => result.map(|_| 0),
        Err(_) => {
            tokio::spawn(async move { child.wait().await });
            Ok(0)
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Unbound {
    Reattach,
    Refuse(&'static str),
}

pub fn unbound(row: Option<&crate::federation::RemoteRow>) -> Unbound {
    match row {
        None => Unbound::Refuse("unknown remote session"),
        Some(row) if row.stale => Unbound::Refuse("remote host is unreachable"),
        Some(row) if row.json["reattach"] == true => Unbound::Reattach,
        Some(_) => Unbound::Refuse("remote session is not bound to a local pane"),
    }
}
