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

pub fn capabilities() -> serde_json::Value {
    let terminals: Vec<String> = { use crate::terminal::Terminal::*; [WezTerm, Kitty, Foot, Alacritty, Tmux] }
        .into_iter()
        .filter(|t| t.available())
        .map(|t| format!("{t:?}").to_lowercase())
        .collect();
    serde_json::json!({"terminals": terminals, "wm": format!("{:?}", crate::wm::Wm::detect()).to_lowercase()})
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
        (false, false) => format!("{project} \u{b7} {task}"),
    };
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

pub fn polybar(view: &serde_json::Value, names: &serde_json::Value) -> String {
    rows(view)
        .iter()
        .map(|row| {
            let colour = match row["status"].as_u64() {
                Some(1 | 4) => "#a6e3a1",
                Some(2) => "#f9e2af",
                Some(3) => "#f38ba8",
                Some(6) => "#fab387",
                _ => "#9399b2",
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
    mut rx: watch::Receiver<Arc<LiveView>>,
    mut focused: watch::Receiver<Option<crate::process::ProcessKey>>,
    path: PathBuf,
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
