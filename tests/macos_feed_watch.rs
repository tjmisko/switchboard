#![cfg(target_os = "macos")]
mod common;

use std::path::Path;
use std::time::{Duration, Instant};
use switchboard::present::watch::FeedWatch;

fn publish(dir: &Path, body: &str) {
    std::fs::write(dir.join("live.tmp"), body).unwrap();
    std::fs::rename(dir.join("live.tmp"), dir.join("live.json")).unwrap();
}

async fn wake_after(mut watch: FeedWatch, act: impl FnOnce()) -> (FeedWatch, Duration) {
    let waiter = tokio::spawn(async move {
        watch.changed().await.unwrap();
        (watch, Instant::now())
    });
    tokio::time::sleep(Duration::from_millis(50)).await;
    let started = Instant::now();
    act();
    let (watch, woke) = tokio::time::timeout(Duration::from_secs(2), waiter)
        .await
        .expect("changed() never returned")
        .unwrap();
    (watch, woke.duration_since(started))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_return_within_5ms_when_the_feed_is_rewritten_by_rename() {
    let dir = common::temp("feed-watch-latency");
    publish(&dir, "0");
    let mut watch = FeedWatch::new(&dir.join("live.json")).unwrap();
    let mut latencies = Vec::new();
    for round in 1..=5 {
        let (next, latency) = wake_after(watch, || publish(&dir, &round.to_string())).await;
        watch = next;
        latencies.push(latency);
    }
    eprintln!("feed watch wake latencies: {latencies:?}");
    assert!(
        latencies
            .iter()
            .all(|latency| *latency < Duration::from_millis(5)),
        "{latencies:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_not_return_when_only_another_file_in_the_directory_changes() {
    let dir = common::temp("feed-watch-unrelated");
    publish(&dir, "0");
    let mut watch = FeedWatch::new(&dir.join("live.json")).unwrap();
    std::fs::write(dir.join("other.json"), "x").unwrap();
    std::fs::rename(dir.join("other.json"), dir.join("other2.json")).unwrap();
    let early = tokio::time::timeout(Duration::from_millis(300), watch.changed()).await;
    assert!(early.is_err(), "changed() returned for an unrelated file");
    let (_, latency) = wake_after(watch, || publish(&dir, "1")).await;
    assert!(latency < Duration::from_millis(50), "{latency:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_keep_waking_when_the_feed_is_deleted_and_recreated() {
    let dir = common::temp("feed-watch-recreate");
    publish(&dir, "0");
    let watch = FeedWatch::new(&dir.join("live.json")).unwrap();
    let (watch, _) = wake_after(watch, || {
        std::fs::remove_file(dir.join("live.json")).unwrap()
    })
    .await;
    let (watch, latency) = wake_after(watch, || publish(&dir, "1")).await;
    assert!(latency < Duration::from_millis(50), "{latency:?}");
    let (_, latency) = wake_after(watch, || publish(&dir, "2")).await;
    assert!(latency < Duration::from_millis(50), "{latency:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_wake_when_the_feed_appears_after_the_watch_starts() {
    let dir = common::temp("feed-watch-late");
    let watch = FeedWatch::new(&dir.join("live.json")).unwrap();
    let (_, latency) = wake_after(watch, || publish(&dir, "0")).await;
    assert!(latency < Duration::from_millis(50), "{latency:?}");
}
