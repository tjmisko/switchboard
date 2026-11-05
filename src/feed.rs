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

pub async fn publish(mut rx: watch::Receiver<Arc<LiveView>>, path: PathBuf) {
    loop {
        let view = rx.borrow_and_update().clone();
        let dest = path.clone();
        let result = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let tmp = dest.with_extension("tmp");
            std::fs::write(&tmp, view.json().to_string())?;
            std::fs::rename(tmp, dest)
        })
        .await;
        match result {
            Ok(Ok(())) => {
                if rx.changed().await.is_err() {
                    return;
                }
            }
            error => {
                eprintln!("feed publication failed: {error:?}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}
