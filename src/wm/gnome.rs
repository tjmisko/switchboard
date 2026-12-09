//! GNOME Shell on Wayland, through the Window Calls extension.

use super::{Window, session::session_var};
use serde_json::Value;
use std::{io, sync::Arc, time::Duration};

const DEST: &str = "org.gnome.Shell";
const OBJECT: &str = "/org/gnome/Shell/Extensions/Windows";
const INTERFACE: &str = "org.gnome.Shell.Extensions.Windows";
const CALL_TIMEOUT: Duration = Duration::from_millis(1500);
const WATCH_POLL: Duration = Duration::from_secs(2);
const MAX_WINDOWS: usize = 128;
const NORMAL_WINDOW: i64 = 0;

pub const EXTENSION: &str = "the Window Calls GNOME Shell extension (window-calls@domandoman.xyz)";
pub const GDBUS: &str = "gdbus, from GLib";

pub fn gnome_desktop() -> bool {
    session_var("XDG_CURRENT_DESKTOP")
        .and_then(|desktop| desktop.into_string().ok())
        .is_some_and(|desktop| {
            desktop
                .split(':')
                .any(|part| part.eq_ignore_ascii_case("gnome"))
        })
}

pub fn available() -> bool {
    if session_var("DBUS_SESSION_BUS_ADDRESS").is_some() {
        return true;
    }
    std::env::var_os("XDG_RUNTIME_DIR")
        .is_some_and(|dir| std::path::Path::new(&dir).join("bus").exists())
}

async fn call(method: &str, args: &[&str]) -> io::Result<String> {
    let mut command = tokio::process::Command::new("gdbus");
    command
        .args(["call", "--session", "--dest", DEST, "--object-path", OBJECT])
        .arg("--method")
        .arg(format!("{INTERFACE}.{method}"))
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    if let Some(bus) = session_var("DBUS_SESSION_BUS_ADDRESS") {
        command.env("DBUS_SESSION_BUS_ADDRESS", bus);
    }
    let output = tokio::time::timeout(CALL_TIMEOUT, command.output()).await??;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "gnome {method} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn call_string(method: &str, args: &[&str]) -> io::Result<String> {
    let reply = call(method, args).await?;
    gvariant_string(&reply)
        .ok_or_else(|| io::Error::other(format!("gnome {method}: unreadable reply")))
}

async fn list() -> io::Result<Value> {
    let text = call_string("List", &[]).await?;
    serde_json::from_str(&text).map_err(io::Error::other)
}

pub async fn missing() -> Option<&'static str> {
    match call("List", &[]).await {
        Ok(_) => None,
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(GDBUS),
        Err(_) => Some(EXTENSION),
    }
}

pub async fn windows() -> io::Result<Vec<Window>> {
    let mut windows = parse_windows(&list().await?);
    windows.truncate(MAX_WINDOWS);
    let titles = futures_util::future::join_all(
        windows
            .iter()
            .filter(|window| window.title.is_empty())
            .map(|window| title(window.address.clone())),
    )
    .await;
    let untitled = windows.iter_mut().filter(|window| window.title.is_empty());
    for (window, title) in untitled.zip(titles) {
        window.title = title.unwrap_or_default();
    }
    Ok(windows)
}

async fn title(address: String) -> io::Result<String> {
    call_string("GetTitle", &[&address]).await
}

pub async fn active_address() -> io::Result<Option<String>> {
    Ok(parse_windows(&list().await?)
        .into_iter()
        .find(|window| window.focused)
        .map(|window| window.address))
}

pub async fn focus(address: &str) -> io::Result<()> {
    if parse_window_id(address).is_none() {
        return Err(io::Error::other("invalid window address"));
    }
    call("Activate", &[address]).await.map(drop)
}

pub async fn watch_layout(
    changed: Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
) {
    let mut last = None;
    loop {
        if let Ok(list) = list().await {
            let windows = parse_windows(&list);
            let focused = windows
                .iter()
                .find(|window| window.focused)
                .map(|window| window.address.clone());
            active.send_if_modified(|now| {
                let moved = *now != focused;
                *now = focused;
                moved
            });
            if last.as_ref().is_some_and(|last| *last != windows) {
                changed.notify_one();
            }
            last = Some(windows);
        }
        tokio::time::sleep(WATCH_POLL).await;
    }
}

pub fn parse_window_id(address: &str) -> Option<u32> {
    if address.is_empty() || !address.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    address.parse().ok()
}

pub fn parse_windows(list: &Value) -> Vec<Window> {
    let mut out = Vec::new();
    for window in list.as_array().into_iter().flatten() {
        let (Some(id), Some(pid)) = (
            window["id"].as_u64().and_then(|id| u32::try_from(id).ok()),
            window["pid"].as_i64().and_then(|p| i32::try_from(p).ok()),
        ) else {
            continue;
        };
        if window["window_type"]
            .as_i64()
            .is_some_and(|kind| kind != NORMAL_WINDOW)
        {
            continue;
        }
        let class = window["wm_class"]
            .as_str()
            .filter(|class| !class.is_empty())
            .or_else(|| window["wm_class_instance"].as_str())
            .unwrap_or("");
        out.push(Window {
            address: id.to_string(),
            pid,
            class: class.into(),
            title: window["title"].as_str().unwrap_or("").into(),
            tag: None,
            workspace: 0,
            at: (
                window["x"].as_i64().unwrap_or(0),
                window["y"].as_i64().unwrap_or(0),
            ),
            focused: window["focus"] == true,
        });
    }
    out
}

// gdbus prints a single string result as a GVariant tuple: ('text',)
pub fn gvariant_string(reply: &str) -> Option<String> {
    let body = reply.trim().strip_prefix('(')?.strip_suffix(",)")?;
    let mut chars = body.chars();
    let quote = chars.next().filter(|q| *q == '\'' || *q == '"')?;
    let mut out = String::new();
    loop {
        let c = chars.next()?;
        if c == quote {
            break;
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        let escaped = match chars.next()? {
            'a' => '\u{7}',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\u{b}',
            'u' => hex(&mut chars, 4)?,
            'U' => hex(&mut chars, 8)?,
            other => other,
        };
        out.push(escaped);
    }
    chars.as_str().is_empty().then_some(out)
}

fn hex(chars: &mut std::str::Chars, digits: usize) -> Option<char> {
    let text: String = chars.by_ref().take(digits).collect();
    if text.len() != digits {
        return None;
    }
    char::from_u32(u32::from_str_radix(&text, 16).ok()?)
}
