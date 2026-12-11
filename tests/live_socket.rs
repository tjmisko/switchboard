#![cfg(unix)]
mod common;

use std::{
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};
use switchboard::{
    feed,
    local::{self, LocalListener},
    model::{events::Focus, live::LiveView},
    present::{
        subscribe::{Change, Subscription},
        subscribe_sync::SyncSubscription,
    },
};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::watch,
    task::JoinHandle,
};

const SOON: Duration = Duration::from_secs(3);

fn dir(name: &str) -> PathBuf {
    common::scratch_dir(format!("sbl-{}-{name}", std::process::id()))
}

fn start(dir: &std::path::Path, first: &str) -> (watch::Sender<Arc<str>>, JoinHandle<()>) {
    let listener = LocalListener::bind(&dir.join("live.sock")).unwrap();
    let (lines, subscribers) = watch::channel(Arc::<str>::from(first));
    (lines, tokio::spawn(feed::serve(listener, subscribers)))
}

async fn next(subscription: &mut Subscription) -> Change {
    tokio::time::timeout(SOON, subscription.next())
        .await
        .expect("a change in time")
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_send_a_snapshot_then_each_publish_within_5_ms_when_subscribed() {
    let dir = dir("fast");
    let (lines, _server) = start(&dir, r#"{"version":0}"#);
    let mut subscription = Subscription::new(&dir.join("live.json"));
    assert_eq!(
        next(&mut subscription).await,
        Change::Line(r#"{"version":0}"#.into())
    );
    assert!(subscription.on_socket());
    let mut latencies = Vec::new();
    for version in 1..=50 {
        let line = format!(r#"{{"version":{version}}}"#);
        let published = Instant::now();
        lines.send_replace(line.as_str().into());
        assert_eq!(next(&mut subscription).await, Change::Line(line));
        latencies.push(published.elapsed());
    }
    latencies.sort();
    eprintln!(
        "publish to receive: median {:?}, max {:?}",
        latencies[latencies.len() / 2],
        latencies[latencies.len() - 1]
    );
    assert!(
        latencies[latencies.len() - 1] < Duration::from_millis(5),
        "{latencies:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_push_the_bytes_written_to_live_json_when_the_daemon_publishes() {
    let dir = dir("bytes");
    let path = dir.join("live.json");
    let (lines, server) = start(&dir, "");
    let (views, receiver) = watch::channel(Arc::new(LiveView::default()));
    let (_focus, focused) = watch::channel(Focus::None);
    let mut subscription = Subscription::new(&path);
    let publisher = tokio::spawn(feed::publish_with(
        receiver,
        focused,
        path.clone(),
        None,
        feed::NO_READERS,
        lines,
    ));
    let Change::Line(first) = next(&mut subscription).await else {
        panic!("no snapshot on the socket");
    };
    let deadline = Instant::now() + SOON;
    while std::fs::read(&path).ok().as_deref() != Some(first.as_bytes()) {
        assert!(
            Instant::now() < deadline,
            "live.json never matched the pushed line"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    views.send_replace(Arc::new(LiveView {
        version: 7,
        ..Default::default()
    }));
    let Change::Line(second) = next(&mut subscription).await else {
        panic!("no line after a publish");
    };
    let json: serde_json::Value = serde_json::from_str(&second).unwrap();
    assert_eq!(json["version"], 7);
    publisher.abort();
    server.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_skip_to_the_latest_view_when_a_subscriber_stalls() {
    let dir = dir("stall");
    let (lines, _server) = start(&dir, "start");
    let (reader, _writer) = local::connect(&dir.join("live.sock")).await.unwrap();
    let big = "x".repeat(64 * 1024);
    let published = Instant::now();
    for n in 0..500 {
        lines.send_replace(format!("{n}{big}").into());
        if n % 50 == 0 {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    }
    assert!(published.elapsed() < Duration::from_millis(500));
    lines.send_replace("last".into());
    let mut reader = BufReader::new(reader).lines();
    let mut count = 0;
    loop {
        let line = tokio::time::timeout(SOON, reader.next_line())
            .await
            .expect("lines keep coming")
            .unwrap()
            .expect("socket still open");
        count += 1;
        if line == "last" {
            break;
        }
    }
    assert!(count < 20, "a stalled subscriber got a backlog of {count}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_resync_with_a_full_snapshot_when_the_daemon_restarts() {
    let dir = dir("resync");
    let path = dir.join("live.json");
    let (lines, server) = start(&dir, "one");
    let mut subscription = Subscription::new(&path);
    assert_eq!(next(&mut subscription).await, Change::Line("one".into()));
    server.abort();
    let _ = server.await;
    drop(lines);
    assert_eq!(next(&mut subscription).await, Change::File);
    assert!(!subscription.on_socket());
    let (_lines, _server) = start(&dir, "two");
    assert_eq!(next(&mut subscription).await, Change::Line("two".into()));
}

#[tokio::test]
async fn should_fall_back_to_live_json_when_no_socket_exists() {
    let dir = dir("fallback");
    let path = dir.join("live.json");
    std::fs::write(&path, "{}").unwrap();
    let mut subscription = Subscription::new(&path);
    assert_eq!(next(&mut subscription).await, Change::File);
    assert!(!subscription.on_socket());
    switchboard::config::atomic(&path, br#"{"version":2}"#).unwrap();
    assert_eq!(next(&mut subscription).await, Change::File);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_refuse_to_bind_when_a_live_daemon_owns_the_socket() {
    let dir = dir("steal");
    let (_lines, _server) = start(&dir, "first");
    let second = LocalListener::bind(&dir.join("live.sock"));
    assert_eq!(
        second.err().map(|e| e.kind()),
        Some(std::io::ErrorKind::AddrInUse)
    );
    let mut subscription = Subscription::new(&dir.join("live.json"));
    assert_eq!(next(&mut subscription).await, Change::Line("first".into()));
}

#[tokio::test]
async fn should_replace_a_stale_socket_when_its_daemon_is_gone() {
    let dir = dir("stale");
    drop(LocalListener::bind(&dir.join("live.sock")).unwrap());
    assert!(dir.join("live.sock").exists());
    LocalListener::bind(&dir.join("live.sock")).unwrap();
}

#[tokio::test]
async fn should_create_the_socket_with_mode_0600_when_bound() {
    let dir = dir("mode");
    let _listener = LocalListener::bind(&dir.join("live.sock")).unwrap();
    let mode = std::fs::metadata(dir.join("live.sock"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn should_read_the_newest_line_without_blocking_when_polled_synchronously() {
    let dir = dir("sync");
    let (lines, server) = start(&dir, "one");
    let socket = dir.join("live.sock");
    let mut subscription =
        tokio::task::spawn_blocking(move || SyncSubscription::connect(&socket).unwrap())
            .await
            .unwrap();
    let mut latest = None;
    let deadline = Instant::now() + SOON;
    while latest.is_none() && Instant::now() < deadline {
        latest = subscription.latest().unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(latest.as_deref(), Some("one"));
    assert_eq!(subscription.latest().unwrap(), None);
    lines.send_replace("two".into());
    lines.send_replace("three".into());
    let mut latest = None;
    while latest.is_none() && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
        latest = subscription.latest().unwrap();
    }
    assert!(matches!(latest.as_deref(), Some("two" | "three")));
    server.abort();
    drop(lines);
    let mut closed = false;
    while !closed && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(5)).await;
        closed = match subscription.latest() {
            Err(error) => error.kind() == std::io::ErrorKind::UnexpectedEof,
            Ok(_) => false,
        };
    }
    assert!(closed, "no end of stream after the daemon left");
}
