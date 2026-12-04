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
const NO_READERS: ReadersRx = None;
#[cfg(not(feature = "attention"))]
const NO_READERS: ReadersRx = ();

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
    publish_with(rx, focused, path, None, NO_READERS).await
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
            let json = json.to_string();
            std::fs::write(&tmp, &json)?;
            std::fs::rename(tmp, dest)?;
            *WRITTEN.lock().unwrap() = json;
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
