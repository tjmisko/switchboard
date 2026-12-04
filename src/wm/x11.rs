//! X11 windows through EWMH.

use crate::wm::Window;
use serde_json::{Value, json};
use std::{io, sync::Arc, time::Duration};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        xproto::{
            AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ConnectionExt, EventMask,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

const MAX_WINDOWS: usize = 512;
const MAX_TEXT_WORDS: u32 = 256;
const STICKY: u32 = 0xFFFF_FFFF;

pub fn socket_path() -> Option<std::path::PathBuf> {
    let display = crate::wm::session_var("DISPLAY")?.into_string().ok()?;
    let number = display.strip_prefix(':')?.split('.').next()?;
    if number.is_empty() || !number.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    Some(format!("/tmp/.X11-unix/X{number}").into())
}

pub fn available() -> bool {
    socket_path().is_some_and(|path| path.exists())
}

pub fn parse_window_id(address: &str) -> Option<u32> {
    let digits = address.strip_prefix("0x")?;
    if digits.is_empty() || digits.len() > 8 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(digits, 16).ok().filter(|id| *id != 0)
}

pub fn parse_windows(snapshot: &Value) -> Vec<Window> {
    let active = snapshot["active"].as_u64().unwrap_or(0);
    let mut out = Vec::new();
    for window in snapshot["windows"].as_array().into_iter().flatten() {
        let (Some(id), Some(pid)) = (
            window["id"].as_u64().filter(|id| *id != 0),
            window["pid"].as_i64().and_then(|p| i32::try_from(p).ok()),
        ) else {
            continue;
        };
        let workspace = match window["desktop"].as_u64() {
            Some(desktop) if desktop != u64::from(STICKY) => {
                i64::try_from(desktop + 1).unwrap_or(0)
            }
            _ => 0,
        };
        let class = window["class"].as_str().unwrap_or("");
        out.push(Window {
            address: format!("0x{id:x}"),
            pid,
            class: class
                .split('\0')
                .rfind(|c| !c.is_empty())
                .unwrap_or("")
                .into(),
            title: window["title"].as_str().unwrap_or("").into(),
            tag: None,
            workspace,
            at: (
                window["x"].as_i64().unwrap_or(0),
                window["y"].as_i64().unwrap_or(0),
            ),
            focused: id == active,
        });
    }
    out
}

pub fn active_window_message(window: u32, atom: u32) -> ClientMessageEvent {
    ClientMessageEvent::new(32, window, atom, [2, 0, 0, 0, 0])
}

fn atom(conn: &RustConnection, name: &str) -> io::Result<u32> {
    let reply = conn
        .intern_atom(false, name.as_bytes())
        .map_err(io::Error::other)?
        .reply()
        .map_err(io::Error::other)?;
    Ok(reply.atom)
}

fn connect() -> io::Result<(RustConnection, u32)> {
    let (conn, screen) = RustConnection::connect(
        crate::wm::session_var("DISPLAY")
            .and_then(|d| d.into_string().ok())
            .as_deref(),
    )
    .map_err(io::Error::other)?;
    let root = conn.setup().roots[screen].root;
    Ok((conn, root))
}

fn words(conn: &RustConnection, window: u32, property: u32, kind: AtomEnum) -> Option<Vec<u32>> {
    let reply = conn
        .get_property(false, window, property, kind, 0, MAX_TEXT_WORDS * 2)
        .ok()?
        .reply()
        .ok()?;
    Some(reply.value32()?.collect())
}

fn text(conn: &RustConnection, window: u32, property: u32, kind: u32) -> Option<String> {
    let reply = conn
        .get_property(false, window, property, kind, 0, MAX_TEXT_WORDS)
        .ok()?
        .reply()
        .ok()?;
    if reply.format != 8 || reply.value.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&reply.value).into_owned())
}

fn snapshot_blocking() -> io::Result<Value> {
    let (conn, root) = connect()?;
    let list = atom(&conn, "_NET_CLIENT_LIST")?;
    let active = atom(&conn, "_NET_ACTIVE_WINDOW")?;
    let pid = atom(&conn, "_NET_WM_PID")?;
    let desktop = atom(&conn, "_NET_WM_DESKTOP")?;
    let net_name = atom(&conn, "_NET_WM_NAME")?;
    let utf8 = atom(&conn, "UTF8_STRING")?;
    let ids = words(&conn, root, list, AtomEnum::WINDOW).unwrap_or_default();
    let active = words(&conn, root, active, AtomEnum::WINDOW)
        .and_then(|w| w.first().copied())
        .unwrap_or(0);
    let mut windows = Vec::new();
    for id in ids.into_iter().take(MAX_WINDOWS) {
        let Some(pid) = words(&conn, id, pid, AtomEnum::CARDINAL).and_then(|w| w.first().copied())
        else {
            continue;
        };
        let title = text(&conn, id, net_name, utf8)
            .or_else(|| text(&conn, id, AtomEnum::WM_NAME.into(), AtomEnum::STRING.into()))
            .unwrap_or_default();
        let class = text(
            &conn,
            id,
            AtomEnum::WM_CLASS.into(),
            AtomEnum::STRING.into(),
        )
        .unwrap_or_default();
        let desktop =
            words(&conn, id, desktop, AtomEnum::CARDINAL).and_then(|w| w.first().copied());
        let Some(at) = conn
            .translate_coordinates(id, root, 0, 0)
            .ok()
            .and_then(|c| c.reply().ok())
        else {
            continue;
        };
        windows.push(json!({
            "id": id,
            "pid": pid,
            "desktop": desktop,
            "title": title,
            "class": class,
            "x": at.dst_x,
            "y": at.dst_y,
        }));
    }
    Ok(json!({ "active": active, "windows": windows }))
}

pub async fn windows() -> io::Result<Vec<Window>> {
    let snapshot = blocking(snapshot_blocking).await?;
    Ok(parse_windows(&snapshot))
}

fn active_blocking() -> io::Result<Option<String>> {
    let (conn, root) = connect()?;
    let active = atom(&conn, "_NET_ACTIVE_WINDOW")?;
    let id = words(&conn, root, active, AtomEnum::WINDOW)
        .and_then(|w| w.first().copied())
        .filter(|id| *id != 0);
    Ok(id.map(|id| format!("0x{id:x}")))
}

pub async fn active_address() -> io::Result<Option<String>> {
    blocking(active_blocking).await
}

pub async fn focus(address: &str) -> io::Result<()> {
    let Some(window) = parse_window_id(address) else {
        return Err(io::Error::other("invalid window address"));
    };
    blocking(move || {
        let (conn, root) = connect()?;
        let event = active_window_message(window, atom(&conn, "_NET_ACTIVE_WINDOW")?);
        conn.send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            event,
        )
        .map_err(io::Error::other)?;
        conn.sync().map_err(io::Error::other)
    })
    .await
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    tokio::time::timeout(
        Duration::from_millis(750),
        tokio::task::spawn_blocking(work),
    )
    .await?
    .map_err(io::Error::other)?
}

fn watch_blocking(changed: &tokio::sync::Notify) -> io::Result<()> {
    let (conn, root) = connect()?;
    let watched = [
        atom(&conn, "_NET_CLIENT_LIST")?,
        atom(&conn, "_NET_ACTIVE_WINDOW")?,
        atom(&conn, "_NET_CURRENT_DESKTOP")?,
    ];
    conn.change_window_attributes(
        root,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
    )
    .map_err(io::Error::other)?
    .check()
    .map_err(io::Error::other)?;
    loop {
        if let Event::PropertyNotify(event) = conn.wait_for_event().map_err(io::Error::other)?
            && watched.contains(&event.atom)
        {
            changed.notify_one();
        }
    }
}

pub async fn watch_layout(
    changed: Arc<tokio::sync::Notify>,
    _active: tokio::sync::watch::Sender<Option<String>>,
) {
    let (done, finished) = tokio::sync::oneshot::channel::<()>();
    std::thread::spawn(move || {
        loop {
            let _ = watch_blocking(&changed);
            std::thread::sleep(Duration::from_secs(2));
            if done.is_closed() {
                return;
            }
        }
    });
    let _ = finished.await;
}
