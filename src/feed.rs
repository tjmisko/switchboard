//! Publishes `live.json` feed.

use crate::model::{events::Focus, live::LiveView};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::watch;

static WRITTEN: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn written() -> String {
    WRITTEN.lock().unwrap().clone()
}

pub fn terminal_names(available: impl Fn(crate::terminal::Terminal) -> bool) -> Vec<String> {
    crate::terminal::Terminal::ALL
        .iter()
        .copied()
        .filter(|t| available(*t))
        .map(|t| t.name().to_string())
        .collect()
}

pub fn capabilities() -> serde_json::Value {
    let terminals = terminal_names(crate::terminal::Terminal::available);
    let wm = crate::wm::Wm::detect().map_or("none", crate::wm::Wm::name);
    // What a session with no pane route is brought forward by.
    let fallback = if cfg!(target_os = "macos") {
        "app"
    } else {
        "window"
    };
    serde_json::json!({"terminals": terminals, "wm": wm, "fallback": fallback})
}

#[cfg(feature = "attention")]
pub type ReadersRx = Option<watch::Receiver<Arc<crate::readers::Snapshot>>>;
#[cfg(not(feature = "attention"))]
pub type ReadersRx = ();

#[cfg(feature = "attention")]
pub const NO_READERS: ReadersRx = None;
#[cfg(not(feature = "attention"))]
pub const NO_READERS: ReadersRx = ();

#[cfg(feature = "attention")]
async fn readers_changed(readers: &mut ReadersRx) {
    let Some(rx) = readers.as_mut() else {
        return std::future::pending().await;
    };
    if rx.changed().await.is_err() {
        *readers = None;
    }
}

#[cfg(not(feature = "attention"))]
async fn readers_changed(_readers: &mut ReadersRx) {
    std::future::pending().await
}

pub async fn publish(
    rx: watch::Receiver<Arc<LiveView>>,
    focused: watch::Receiver<Focus>,
    path: PathBuf,
) {
    let (lines, _) = watch::channel(Arc::from(""));
    publish_with(rx, focused, path, None, NO_READERS, lines).await
}

pub async fn serve(listener: crate::local::LocalListener, lines: watch::Receiver<Arc<str>>) {
    loop {
        match listener.accept().await {
            Ok((_, out)) => drop(tokio::spawn(subscriber(out, lines.clone()))),
            Err(error) => {
                eprintln!("live socket accept failed: {error}");
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        }
    }
}

// A slow subscriber skips to the latest line; publishing never waits on one.
async fn subscriber(mut out: crate::local::Writer, mut lines: watch::Receiver<Arc<str>>) {
    use tokio::io::AsyncWriteExt;
    loop {
        let line = lines.borrow_and_update().clone();
        if !line.is_empty() {
            let mut bytes = Vec::with_capacity(line.len() + 1);
            bytes.extend_from_slice(line.as_bytes());
            bytes.push(b'\n');
            if out.write_all(&bytes).await.is_err() {
                return;
            }
        }
        if lines.changed().await.is_err() {
            return;
        }
    }
}

pub fn combine(
    json: &mut serde_json::Value,
    view: &LiveView,
    remote: &crate::federation::RemoteView,
    focus: &Focus,
) {
    let version = json["version"].as_u64().unwrap_or(0) + remote.revision;
    json["version"] = version.into();
    if !remote.hosts.is_empty() {
        json["hosts"] = remote
            .hosts
            .iter()
            .map(crate::federation::HostStatus::json)
            .collect();
    }
    if remote.rows.is_empty() {
        return;
    }
    let mut locals: Vec<Option<serde_json::Value>> = json["targets"]
        .as_array_mut()
        .map(std::mem::take)
        .unwrap_or_default()
        .into_iter()
        .map(Some)
        .collect();
    let merged = crate::federation::merge(&view.targets, &remote.rows)
        .into_iter()
        .filter_map(|row| match row {
            crate::federation::Merged::Local(i, _) => locals.get_mut(i)?.take(),
            crate::federation::Merged::Remote(r) => {
                let mut row = r.json.clone();
                row["focused"] = matches!(focus, Focus::Remote(key) if *key == r.key).into();
                Some(row)
            }
        })
        .collect();
    json["targets"] = serde_json::Value::Array(merged);
}

pub async fn publish_with(
    mut rx: watch::Receiver<Arc<LiveView>>,
    mut focused: watch::Receiver<Focus>,
    path: PathBuf,
    mut remote: Option<watch::Receiver<Arc<crate::federation::RemoteView>>>,
    mut readers: ReadersRx,
    lines: watch::Sender<Arc<str>>,
) {
    let owner = crate::process::key_for_pid(std::process::id() as i32).expect("publisher identity");
    let capabilities = capabilities();
    let mut focus_open = true;
    loop {
        let view = rx.borrow_and_update().clone();
        let focus = if focus_open {
            focused.borrow_and_update().clone()
        } else {
            Focus::None
        };
        let remote_view = remote.as_mut().map(|r| r.borrow_and_update().clone());
        #[cfg(feature = "attention")]
        let reader_rows = readers.as_mut().map(|r| r.borrow_and_update().clone());
        let dest = path.clone();
        let capabilities = capabilities.clone();
        let lines = lines.clone();
        let result = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let tmp = dest.with_extension("tmp");
            let mut json = view.json();
            json["capabilities"] = capabilities;
            json["publisher_pid"] = owner.pid.into();
            json["publisher_started"] = owner.starttime.into();
            json["publisher_boot"] = format!("{:032x}", owner.boot).into();
            for (row, target) in json["targets"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .zip(&view.targets)
            {
                row["focused"] = (focus == Focus::Local(target.key)).into();
            }
            #[cfg(feature = "attention")]
            if let Some(rows) = reader_rows {
                crate::readers::annotate(&mut json, &view.targets, &rows);
            }
            if let Some(remote_view) = remote_view {
                combine(&mut json, &view, &remote_view, &focus);
            }
            let json: Arc<str> = json.to_string().into();
            lines.send_if_modified(|current| {
                let changed = *current != json;
                if changed {
                    *current = json.clone();
                }
                changed
            });
            std::fs::write(&tmp, json.as_bytes())?;
            std::fs::rename(tmp, dest)?;
            *WRITTEN.lock().unwrap() = json.to_string();
            Ok(())
        })
        .await;
        match result {
            Ok(Ok(())) => {
                tokio::select! {
                    result = rx.changed() => if result.is_err() { return; },
                    result = focused.changed(), if focus_open => if result.is_err() { focus_open = false; },
                    result = async { remote.as_mut().unwrap().changed().await }, if remote.is_some() => if result.is_err() { remote = None; },
                    _ = readers_changed(&mut readers) => {},
                }
            }
            error => {
                eprintln!("feed publication failed: {error:?}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}
