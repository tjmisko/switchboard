//! niri.

use super::{Window, session::session_var};
use serde_json::Value;
use std::{collections::HashMap, io};

const NIRI_MAX_REPLY: u64 = 16 << 20;

pub(super) fn niri_socket() -> Option<std::path::PathBuf> {
    session_var("NIRI_SOCKET").map(std::path::PathBuf::from)
}

#[cfg(unix)]
async fn niri_connect() -> io::Result<tokio::net::UnixStream> {
    let path = niri_socket().ok_or_else(|| io::Error::other("no niri socket"))?;
    tokio::net::UnixStream::connect(path).await
}

async fn niri_read_line<R: tokio::io::AsyncBufRead + Unpin>(reader: &mut R) -> io::Result<Vec<u8>> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    let mut line = Vec::new();
    reader
        .take(NIRI_MAX_REPLY)
        .read_until(b'\n', &mut line)
        .await?;
    if line.last() != Some(&b'\n') {
        return Err(io::Error::other("niri ipc reply cut short"));
    }
    Ok(line)
}

fn niri_reply(line: &[u8], key: &str) -> io::Result<Value> {
    let mut reply: Value = serde_json::from_slice(line).map_err(io::Error::other)?;
    if let Some(error) = reply.get("Err") {
        return Err(io::Error::other(format!("niri: {error}")));
    }
    let Some(ok) = reply.get_mut("Ok") else {
        return Err(io::Error::other("niri ipc reply has no result"));
    };
    if ok == key {
        return Ok(Value::Null);
    }
    ok.get_mut(key)
        .map(Value::take)
        .ok_or_else(|| io::Error::other(format!("niri ipc reply is not {key}")))
}

#[cfg(unix)]
async fn niri_request(request: &Value, key: &str) -> io::Result<Value> {
    use tokio::io::AsyncWriteExt;
    let exchange = async {
        let mut stream = niri_connect().await?;
        let mut body = serde_json::to_vec(request).map_err(io::Error::other)?;
        body.push(b'\n');
        stream.write_all(&body).await?;
        let line = niri_read_line(&mut tokio::io::BufReader::new(stream)).await?;
        niri_reply(&line, key)
    };
    tokio::time::timeout(std::time::Duration::from_millis(750), exchange).await?
}

#[cfg(unix)]
pub(super) async fn niri_windows() -> io::Result<Vec<Window>> {
    let windows = niri_request(&Value::from("Windows"), "Windows").await?;
    let workspaces = niri_request(&Value::from("Workspaces"), "Workspaces").await?;
    Ok(parse_niri_windows(&windows, &workspaces))
}

#[cfg(unix)]
pub(super) async fn niri_active() -> io::Result<Option<String>> {
    let window = niri_request(&Value::from("FocusedWindow"), "FocusedWindow").await?;
    Ok(window["id"].as_u64().map(|id| id.to_string()))
}

#[cfg(unix)]
pub(super) async fn focus_niri(address: &str) -> io::Result<()> {
    let digits = address.bytes().all(|c| c.is_ascii_digit());
    let Some(id) = address.parse::<u64>().ok().filter(|_| digits) else {
        return Err(io::Error::other("invalid window address"));
    };
    let action = serde_json::json!({"Action": {"FocusWindow": {"id": id}}});
    niri_request(&action, "Handled").await.map(|_| ())
}

#[cfg(unix)]
pub(super) async fn watch_niri(
    changed: std::sync::Arc<tokio::sync::Notify>,
    active: tokio::sync::watch::Sender<Option<String>>,
) {
    use tokio::io::AsyncWriteExt;
    loop {
        if let Ok(mut stream) = niri_connect().await
            && stream.write_all(b"\"EventStream\"\n").await.is_ok()
        {
            let mut reader = tokio::io::BufReader::new(stream);
            let mut events = NiriEvents::default();
            if let Ok(line) = niri_read_line(&mut reader).await
                && niri_reply(&line, "Handled").is_ok()
            {
                while let Ok(line) = niri_read_line(&mut reader).await {
                    let update = events.read(&line);
                    if let Some(focus) = update.focus {
                        active.send_replace(focus);
                    }
                    if update.layout {
                        changed.notify_one();
                    }
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct NiriUpdate {
    pub focus: Option<Option<String>>,
    pub layout: bool,
}

// A title change also arrives as WindowOpenedOrChanged, so only a new or moved window is a layout change.
#[derive(Default)]
pub struct NiriEvents {
    placed: HashMap<u64, (Value, Value)>,
}

impl NiriEvents {
    pub fn read(&mut self, line: &[u8]) -> NiriUpdate {
        let mut update = NiriUpdate::default();
        let Ok(Value::Object(event)) = serde_json::from_slice::<Value>(line) else {
            return update;
        };
        let Some((name, body)) = event.into_iter().next() else {
            return update;
        };
        match name.as_str() {
            "WindowFocusChanged" => update.focus = Some(window_id(&body["id"])),
            "WindowsChanged" => {
                let windows = body["windows"].as_array().cloned().unwrap_or_default();
                self.placed.clear();
                for window in &windows {
                    self.place(window);
                }
                let focused = windows.iter().find(|w| w["is_focused"] == true);
                update.focus = Some(focused.and_then(|w| window_id(&w["id"])));
                update.layout = true;
            }
            "WindowOpenedOrChanged" => {
                let window = &body["window"];
                update.layout = self.place(window);
                if window["is_focused"] == true {
                    update.focus = Some(window_id(&window["id"]));
                }
            }
            "WindowClosed" => {
                if let Some(id) = body["id"].as_u64() {
                    self.placed.remove(&id);
                }
                update.layout = true;
            }
            "WindowLayoutsChanged" | "WorkspacesChanged" => update.layout = true,
            _ => {}
        }
        update
    }

    fn place(&mut self, window: &Value) -> bool {
        let Some(id) = window["id"].as_u64() else {
            return false;
        };
        let at = (
            window["workspace_id"].clone(),
            window["is_floating"].clone(),
        );
        self.placed.insert(id, at.clone()) != Some(at)
    }
}

fn window_id(id: &Value) -> Option<String> {
    id.as_u64().map(|id| id.to_string())
}

pub fn parse_niri_windows(windows: &Value, workspaces: &Value) -> Vec<Window> {
    // niri counts idx per monitor, so number every workspace in output then idx order.
    let mut places: Vec<(Option<&str>, i64, u64)> = workspaces
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|w| Some((w["output"].as_str(), w["idx"].as_i64()?, w["id"].as_u64()?)))
        .collect();
    places.sort_by_key(|&(output, idx, _)| (output.is_none(), output, idx));
    let index: HashMap<u64, i64> = places
        .iter()
        .zip(1..)
        .map(|(&(_, _, id), number)| (id, number))
        .collect();
    let mut out = Vec::new();
    for window in windows.as_array().into_iter().flatten() {
        let Some(id) = window["id"].as_u64() else {
            continue;
        };
        let workspace = window["workspace_id"]
            .as_u64()
            .and_then(|id| index.get(&id).copied())
            .unwrap_or(0);
        let column = &window["layout"]["pos_in_scrolling_layout"];
        out.push(Window {
            address: id.to_string(),
            pid: window["pid"]
                .as_i64()
                .and_then(|p| i32::try_from(p).ok())
                .unwrap_or(0),
            class: window["app_id"].as_str().unwrap_or("").into(),
            title: window["title"].as_str().unwrap_or("").into(),
            tag: None,
            workspace,
            at: (
                column[0].as_i64().unwrap_or(0),
                column[1].as_i64().unwrap_or(0),
            ),
            focused: window["is_focused"] == true,
        });
    }
    out
}
