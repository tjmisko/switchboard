use crate::live::LiveView;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::watch;

pub fn bar(view: &serde_json::Value) -> serde_json::Value {
    let rows = view["targets"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let attention = rows.iter().filter(|t| t["status"] == 3).count();
    let working = rows
        .iter()
        .filter(|t| t["status"] == 1 || t["status"] == 4)
        .count();
    serde_json::json!({"text": format!("{} agents · {} working · {} attention", rows.len(), working, attention),
        "class": if attention > 0 { "attention" } else { "normal" },
        "tooltip": rows.iter().map(|t| format!("{} · {}", t["title"].as_str().unwrap_or_default(), t["project"].as_str().unwrap_or_default())).collect::<Vec<_>>().join("\n") })
}

pub async fn publish(
    mut rx: watch::Receiver<Arc<LiveView>>,
    mut focused: watch::Receiver<Option<crate::process::ProcessKey>>,
    path: PathBuf,
) {
    let owner = crate::process::key_for_pid(std::process::id() as i32).expect("publisher identity");
    let mut focus_open = true;
    loop {
        let view = rx.borrow_and_update().clone();
        let focus = if focus_open {
            *focused.borrow_and_update()
        } else {
            None
        };
        let dest = path.clone();
        let result = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let tmp = dest.with_extension("tmp");
            let mut json = view.json();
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
            std::fs::write(&tmp, json.to_string())?;
            std::fs::rename(tmp, dest)
        })
        .await;
        match result {
            Ok(Ok(())) => {
                tokio::select! {
                    result = rx.changed() => if result.is_err() { return; },
                    result = focused.changed(), if focus_open => if result.is_err() { focus_open = false; },
                }
            }
            error => {
                eprintln!("feed publication failed: {error:?}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}
