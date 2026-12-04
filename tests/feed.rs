mod common;

use std::{sync::Arc, time::Duration};
use switchboard::{
    feed,
    model::live::{LiveView, Target},
    present,
};

#[tokio::test]
async fn losing_focus_updates_does_not_stop_live_publication() {
    let dir = common::scratch(format!("switchboard-feed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("live.json");
    let (views, receiver) = tokio::sync::watch::channel(Arc::new(LiveView::default()));
    let (focused, focus_rx) = tokio::sync::watch::channel(switchboard::model::events::Focus::None);
    drop(focused);
    let task = tokio::spawn(feed::publish(receiver, focus_rx, path.clone()));
    views.send_replace(Arc::new(LiveView {
        version: 42,
        ..Default::default()
    }));
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let current = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
            if current.is_some_and(|json| json["version"] == 42) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(!task.is_finished());
    drop(views);
    task.await.unwrap();
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

fn target(key: switchboard::model::agents::AgentKey) -> Target {
    Target {
        key,
        location: None,
        title: "task".into(),
        project: "pro".into(),
        session: None,
        observed_at: 0,
        status: switchboard::model::status::Status::Working,
        suspended: false,
        status_since: 0,
        harness: switchboard::Harness::Claude,
        cwd: None,
        children: 0,
        children_seen: 0,
        place: None,
        provider: None,
        model: None,
        subagents: Vec::new(),
        parent: None,
        waiting_on: Vec::new(),
        services: Vec::new(),
    }
}

#[tokio::test]
async fn should_publish_a_selector_when_a_row_is_local() {
    let dir = common::scratch(format!("switchboard-feed-selector-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("live.json");
    let key = switchboard::process::ProcessKey {
        pid: 42,
        starttime: 100,
        boot: 1,
    };
    let targets = vec![
        target(key.into()),
        target(switchboard::model::agents::AgentKey::Reported { serial: 7 }),
    ];
    let (_views, receiver) = tokio::sync::watch::channel(Arc::new(LiveView {
        version: 1,
        targets,
        ..Default::default()
    }));
    let (_focus, focus_rx) = tokio::sync::watch::channel(switchboard::model::events::Focus::None);
    let task = tokio::spawn(feed::publish(receiver, focus_rx, path.clone()));
    let json = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let current = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
            if let Some(json) = current {
                break json;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    assert_eq!(
        json["targets"][0]["selector"],
        "boot:00000000000000000000000000000001:pid:42:start:100"
    );
    assert_eq!(json["targets"][1]["serial"], 7);
    assert!(json["targets"][1].get("selector").is_none());
}

#[test]
fn should_render_a_grey_dot_when_a_polybar_row_has_status_5() {
    let view = serde_json::json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"task", "project":"pro", "agent":"claude", "cwd":"/tmp", "status":5, "tty":1, "observed_at":0}]});
    let feed = present::Feed::from_json(&view);
    let out = switchboard::bar::format::polybar::line(&present::cells(
        &feed,
        &present::Projects::default(),
        0,
    ));
    assert!(out.contains("%{F#9399b2}\u{25cf}%{F-}"), "{out}");
}
