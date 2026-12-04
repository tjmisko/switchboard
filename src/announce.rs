//! Tells the local terminal which session a pane shows when the agent runs over ssh, by writing a
//! user variable to the pane's tty. Also holds the focus token the WezTerm integration checks.

use crate::{model::agents::AgentKey, model::live::LiveView, process::ProcessKey};
use std::{
    collections::HashSet,
    io::Write,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::PathBuf,
    sync::Arc,
};
use tokio::sync::watch;

const MAX_VALUE: usize = 512;

fn has_var(environ: &[u8], name: &[u8]) -> bool {
    environ
        .split(|b| *b == 0)
        .any(|entry| entry.len() > name.len() && entry.starts_with(name))
}

pub fn ssh_session(environ: &[u8]) -> bool {
    has_var(environ, b"SSH_CONNECTION=") || has_var(environ, b"SSH_CLIENT=")
}

pub fn tmux_session(environ: &[u8]) -> bool {
    has_var(environ, b"TMUX=")
}

pub fn tmux_passthrough(bytes: &[u8]) -> Vec<u8> {
    let mut out = b"\x1bPtmux;".to_vec();
    for byte in bytes {
        if *byte == 0x1b {
            out.push(0x1b);
        }
        out.push(*byte);
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

pub fn announcement(environ: &[u8], value: &str) -> Option<Vec<u8>> {
    if !ssh_session(environ) {
        return None;
    }
    let bytes = user_var(value)?;
    if tmux_session(environ) {
        return Some(tmux_passthrough(&bytes));
    }
    Some(bytes)
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, b)| n | (u32::from(*b) << (16 - 8 * i)));
        for i in 0..4 {
            match i <= chunk.len() {
                true => out.push(TABLE[(n >> (18 - 6 * i) & 63) as usize] as char),
                false => out.push('='),
            }
        }
    }
    out
}

pub fn session_value(hostname: &str, key: ProcessKey) -> String {
    format!(
        "{hostname}:boot:{:032x}:pid:{}:start:{}",
        key.boot, key.pid, key.starttime
    )
}

pub fn user_var(value: &str) -> Option<Vec<u8>> {
    if value.is_empty() || value.len() > MAX_VALUE || value.chars().any(char::is_control) {
        return None;
    }
    Some(
        format!(
            "\x1b]1337;SetUserVar=SWITCHBOARD_SESSION={}\x07",
            base64(value.as_bytes())
        )
        .into_bytes(),
    )
}

/// Secret in `runtime_dir/focus-token` (0600) that a raise request must carry.
pub fn focus_token() -> std::io::Result<String> {
    use std::{io::Read, sync::Mutex};
    static TOKEN: Mutex<Option<String>> = Mutex::new(None);
    let mut held = TOKEN.lock().unwrap_or_else(|e| e.into_inner());
    let path = crate::config::runtime_dir().join("focus-token");
    let token = match held.take() {
        Some(token) => token,
        None => {
            let mut bytes = [0u8; 16];
            std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
            bytes.iter().map(|b| format!("{b:02x}")).collect()
        }
    };
    let token = held.insert(token);
    if std::fs::read_to_string(&path).is_ok_and(|on_disk| on_disk == *token) {
        return Ok(token.clone());
    }
    let temp = path.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_file(&temp);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    file.write_all(token.as_bytes())?;
    std::fs::rename(&temp, &path)?;
    Ok(token.clone())
}

/// Asks the WezTerm integration to raise this pane's window; the nonce makes each request new.
pub fn focus_var(token: &str, nonce: &str) -> Vec<u8> {
    format!(
        "\x1b]1337;SetUserVar=SWITCHBOARD_FOCUS={}\x07",
        base64(format!("{token}:{nonce}").as_bytes())
    )
    .into_bytes()
}

pub use crate::sys::tty_path;

pub fn write_to(path: &PathBuf, bytes: &[u8]) -> std::io::Result<()> {
    let mut tty = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(
            rustix::fs::OFlags::NOCTTY.bits() as i32 | rustix::fs::OFlags::NONBLOCK.bits() as i32,
        )
        .open(path)?;
    if tty.metadata()?.uid() != rustix::process::getuid().as_raw() {
        return Err(std::io::Error::other("tty is not ours"));
    }
    tty.write_all(bytes)
}

fn announce_one(key: ProcessKey, tty: i32, hostname: &str) {
    if crate::process::key_for_pid(key.pid) != Some(key) {
        return;
    }
    let Some(environ) = crate::sys::environ(key.pid) else {
        return;
    };
    let (Some(path), Some(bytes)) = (
        tty_path(tty),
        announcement(&environ, &session_value(hostname, key)),
    ) else {
        return;
    };
    let _ = write_to(&path, &bytes);
}

pub async fn run(mut live: watch::Receiver<Arc<LiveView>>) {
    let hostname = crate::stream::hostname();
    if hostname.is_empty() {
        return;
    }
    let mut seen: HashSet<AgentKey> = HashSet::new();
    loop {
        let view = live.borrow_and_update().clone();
        seen.retain(|key| view.targets.iter().any(|t| t.key == *key));
        for target in &view.targets {
            if seen.insert(target.key)
                && let Some(key) = target.key.process()
                && let Some(tty) = target
                    .location
                    .and_then(crate::model::location::Location::tty)
            {
                let hostname = hostname.clone();
                tokio::task::spawn_blocking(move || announce_one(key, tty, &hostname));
            }
        }
        if live.changed().await.is_err() {
            return;
        }
    }
}
