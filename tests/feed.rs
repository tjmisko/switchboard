use switchboard::{feed, live::LiveView};
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn losing_focus_updates_does_not_stop_live_publication() {
    let dir = std::env::temp_dir().join(format!("switchboard-feed-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("live.json");
    let (views, receiver) = tokio::sync::watch::channel(Arc::new(LiveView::default()));
    let (focused, focus_rx) = tokio::sync::watch::channel(None);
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
