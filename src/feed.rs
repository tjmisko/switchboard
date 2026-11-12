use crate::live::LiveView;
use crate::status::Status;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::watch;

pub fn bar(view: &serde_json::Value) -> serde_json::Value {
    let rows = view["targets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let live = || rows.iter().filter(|t| t["suspended"] != true);
    let attention = live().filter(|t| Status::from_json(&t["status"]) == Status::Permission).count();
    let working = live().filter(|t| Status::from_json(&t["status"]).is_working()).count();
    serde_json::json!({"text": format!("{} agents · {} working · {} attention", rows.len(), working, attention),
        "class": if attention > 0 { "attention" } else { "normal" },
        "tooltip": rows.iter().map(|t| format!("{} · {}", t["title"].as_str().unwrap_or_default(), t["project"].as_str().unwrap_or_default())).collect::<Vec<_>>().join("\n") })
}

pub fn capabilities() -> serde_json::Value {
    #[cfg(target_os = "linux")]
    let known = { use crate::terminal::Terminal::*; [WezTerm, Kitty, Foot, Alacritty, Tmux] };
    #[cfg(target_os = "macos")]
    let known = [crate::terminal::Terminal::WezTerm];
    let terminals: Vec<String> = known
        .into_iter()
        .filter(|t| t.available())
        .map(|t| format!("{t:?}").to_lowercase())
        .collect();
    let wm = crate::wm::Wm::detect().map_or("none".into(), |wm| format!("{wm:?}").to_lowercase());
    serde_json::json!({"terminals": terminals, "wm": wm})
}

fn rows(view: &serde_json::Value) -> &[serde_json::Value] {
    view["targets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

fn label(row: &serde_json::Value, names: &serde_json::Value) -> String {
    let (project, _, task) = crate::waybar::display_name(row, names);
    let text = match (project.is_empty(), task.is_empty()) {
        (_, true) => project,
        (true, false) => task,
        (false, false) => format!("{project} {task}"),
    };
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

pub fn polybar(view: &serde_json::Value, names: &serde_json::Value) -> String {
    rows(view)
        .iter()
        .map(|row| {
            let colour = if row["stale"] == true || row["suspended"] == true {
                Status::Unknown.colour()
            } else {
                Status::from_json(&row["status"]).colour()
            };
            let text: String = label(row, names).chars().take(24).collect();
            let text = text.replace('%', "%%");
            let mut cell = format!("%{{F{colour}}}\u{25cf}%{{F-}} {text}");
            if row["focused"] == true {
                cell = format!("%{{u#fab387}}%{{+u}}{cell}%{{-u}}");
            }
            let command = format!("switchboard focus {}", crate::waybar::selector(row)).replace(':', "\\:");
            format!("%{{A1:{command}:}}{cell}%{{A}}")
        })
        .collect::<Vec<_>>()
        .join("  ")
}

pub fn pick(view: &serde_json::Value, names: &serde_json::Value) -> String {
    let clean = |text: &str| text.replace(|c: char| c.is_control(), " ");
    rows(view)
        .iter()
        .map(|row| {
            let workspace = row["workspace"].as_i64().map(|n| n.to_string()).unwrap_or_default();
            format!(
                "{}\t{}\t{}\t{}\n",
                crate::waybar::selector(row),
                label(row, names),
                workspace,
                clean(row["cwd"].as_str().unwrap_or_default())
            )
        })
        .collect()
}

pub async fn publish(
    rx: watch::Receiver<Arc<LiveView>>,
    focused: watch::Receiver<Option<crate::process::ProcessKey>>,
    path: PathBuf,
) {
    publish_with(rx, focused, path, None).await
}

pub fn combine(
    json: &mut serde_json::Value,
    view: &LiveView,
    remote: &crate::federation::RemoteView,
) {
    let version = json["version"].as_u64().unwrap_or(0) + remote.revision;
    json["version"] = version.into();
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
            crate::federation::Merged::Remote(r) => Some(r.json.clone()),
        })
        .collect();
    json["targets"] = serde_json::Value::Array(merged);
}

pub async fn publish_with(
    mut rx: watch::Receiver<Arc<LiveView>>,
    mut focused: watch::Receiver<Option<crate::process::ProcessKey>>,
    path: PathBuf,
    mut remote: Option<watch::Receiver<Arc<crate::federation::RemoteView>>>,
) {
    let owner = crate::process::key_for_pid(std::process::id() as i32).expect("publisher identity");
    let capabilities = capabilities();
    let mut focus_open = true;
    loop {
        let view = rx.borrow_and_update().clone();
        let focus = if focus_open {
            *focused.borrow_and_update()
        } else {
            None
        };
        let remote_view = remote.as_mut().map(|r| r.borrow_and_update().clone());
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
                row["focused"] = (focus == Some(target.key)).into();
            }
            if let Some(remote_view) = remote_view {
                combine(&mut json, &view, &remote_view);
            }
            std::fs::write(&tmp, json.to_string())?;
            std::fs::rename(tmp, dest)
        })
        .await;
        match result {
            Ok(Ok(())) => {
                tokio::select! {
                    result = rx.changed() => if result.is_err() { return; },
                    result = focused.changed(), if focus_open => if result.is_err() { focus_open = false; },
                    result = async { remote.as_mut().unwrap().changed().await }, if remote.is_some() => if result.is_err() { remote = None; },
                }
            }
            error => {
                eprintln!("feed publication failed: {error:?}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}
