use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use switchboard::stream::{self, MAX_LINE};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::Notify,
};

mod common;

fn view(version: u64) -> Value {
    json!({"v": 2, "version": version, "generated_at": 1, "omitted": 0,
        "publisher_pid": 1, "publisher_started": 2, "publisher_boot": "00000000000000000000000000000001",
        "targets": [{"pid": 42, "starttime": 100, "boot": "00000000000000000000000000000001", "title": "t", "project": "p", "status": 2}]})
}

#[derive(Default)]
struct Shared {
    view: Mutex<Option<Value>>,
    changed: Notify,
    reads: AtomicUsize,
}

impl Shared {
    fn new(view: Option<Value>) -> Arc<Shared> {
        Arc::new(Shared {
            view: Mutex::new(view),
            ..Shared::default()
        })
    }

    fn publish(&self, view: Option<Value>) {
        *self.view.lock().unwrap() = view;
        self.changed.notify_one();
    }
}

fn start(shared: &Arc<Shared>) -> tokio::io::Lines<BufReader<tokio::io::DuplexStream>> {
    let (writer, reader) = tokio::io::duplex(1 << 21);
    let shared = shared.clone();
    let mut started = false;
    let source = move || {
        let shared = shared.clone();
        let wait = std::mem::replace(&mut started, true);
        async move {
            if wait {
                shared.changed.notified().await;
            }
            shared.reads.fetch_add(1, Ordering::SeqCst);
            Ok(shared.view.lock().unwrap().clone())
        }
    };
    tokio::spawn(stream::stream(
        source,
        "alpha",
        true,
        writer,
        Duration::from_secs(10),
    ));
    BufReader::new(reader).lines()
}

async fn next(lines: &mut tokio::io::Lines<BufReader<tokio::io::DuplexStream>>) -> Value {
    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
}

#[tokio::test(start_paused = true)]
async fn should_write_one_complete_snapshot_per_line_when_the_view_changes() {
    let shared = Shared::new(Some(view(1)));
    let mut lines = start(&shared);
    let first = next(&mut lines).await;
    assert_eq!(first["version"], 1);
    assert_eq!(first["hostname"], "alpha");
    assert_eq!(first["targets"].as_array().unwrap().len(), 1);
    shared.publish(Some(view(2)));
    assert_eq!(next(&mut lines).await["version"], 2);
}

#[tokio::test(start_paused = true)]
async fn should_not_repeat_a_snapshot_when_the_view_is_unchanged() {
    let shared = Shared::new(Some(view(1)));
    let mut lines = start(&shared);
    next(&mut lines).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    shared.publish(Some(view(1)));
    tokio::time::sleep(Duration::from_secs(1)).await;
    shared.publish(Some(view(2)));
    assert_eq!(next(&mut lines).await["version"], 2);
}

#[tokio::test(start_paused = true)]
async fn should_write_a_heartbeat_when_ten_seconds_pass_without_a_change() {
    let shared = Shared::new(Some(view(1)));
    let mut lines = start(&shared);
    next(&mut lines).await;
    let sent = tokio::time::Instant::now();
    let beat = next(&mut lines).await;
    assert_eq!(sent.elapsed(), Duration::from_secs(10));
    assert_eq!(beat["heartbeat"], true);
    assert_eq!(beat["hostname"], "alpha");
    assert!(beat.get("targets").is_none());
}

#[tokio::test(start_paused = true)]
async fn should_not_heartbeat_when_the_published_view_is_unavailable() {
    let shared = Shared::new(None);
    let mut lines = start(&shared);
    tokio::time::sleep(Duration::from_secs(60)).await;
    shared.publish(Some(view(3)));
    assert_eq!(next(&mut lines).await["version"], 3);
}

#[tokio::test(start_paused = true)]
async fn should_stop_heartbeats_when_the_view_becomes_unavailable() {
    let shared = Shared::new(Some(view(1)));
    let mut lines = start(&shared);
    next(&mut lines).await;
    shared.publish(None);
    tokio::time::sleep(Duration::from_secs(60)).await;
    shared.publish(Some(view(2)));
    assert_eq!(next(&mut lines).await["version"], 2);
}

#[tokio::test(start_paused = true)]
async fn should_not_read_live_json_when_nothing_changed() {
    let shared = Shared::new(Some(view(1)));
    let mut lines = start(&shared);
    next(&mut lines).await;
    for _ in 0..6 {
        assert_eq!(next(&mut lines).await["heartbeat"], true);
    }
    assert_eq!(shared.reads.load(Ordering::SeqCst), 1);
    shared.publish(Some(view(2)));
    assert_eq!(next(&mut lines).await["version"], 2);
    assert_eq!(shared.reads.load(Ordering::SeqCst), 2);
}

#[tokio::test(start_paused = true)]
async fn should_send_the_latest_snapshot_when_changes_are_coalesced() {
    let shared = Shared::new(Some(view(1)));
    let mut lines = start(&shared);
    next(&mut lines).await;
    shared.publish(Some(view(2)));
    shared.publish(Some(view(3)));
    shared.publish(Some(view(4)));
    assert_eq!(next(&mut lines).await["version"], 4);
}

async fn spawn_stream(
    dir: &std::path::Path,
) -> (
    tokio::process::Child,
    tokio::io::Lines<BufReader<tokio::process::ChildStdout>>,
) {
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .arg("stream")
        .env("SWITCHBOARD_RUNTIME_DIR", dir)
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env_remove("SWITCHBOARD_PROJECTS")
        .env_remove("SWITCHBOARD_DASHBOARD_SETTINGS")
        .stdout(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let lines = BufReader::new(child.stdout.take().unwrap()).lines();
    (child, lines)
}

fn publish(dir: &std::path::Path, version: u64, publisher: i32) {
    let key = switchboard::process::key_for_pid(publisher).unwrap();
    let mut live = view(version);
    live["publisher_pid"] = key.pid.into();
    live["publisher_started"] = key.starttime.into();
    live["publisher_boot"] = format!("{:032x}", key.boot).into();
    switchboard::config::atomic(&dir.join("live.json"), live.to_string().as_bytes()).unwrap();
}

async fn within<T>(seconds: u64, future: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(seconds), future)
        .await
        .expect("timed out")
}

#[tokio::test]
async fn should_send_the_latest_snapshot_when_live_json_is_replaced() {
    let dir = common::scratch(format!("switchboard-stream-follow-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let me = std::process::id() as i32;
    publish(&dir, 1, me);
    let (_child, mut lines) = spawn_stream(&dir).await;
    assert_eq!(within(5, next_line(&mut lines)).await["version"], 1);
    publish(&dir, 2, me);
    assert_eq!(within(5, next_line(&mut lines)).await["version"], 2);
    for version in 3..=40 {
        publish(&dir, version, me);
    }
    let last = within(5, async {
        loop {
            let line = next_line(&mut lines).await;
            if line["version"] == 40 {
                return line;
            }
        }
    })
    .await;
    assert_eq!(last["hostname"], stream::hostname());
}

#[tokio::test]
async fn should_stop_heartbeats_when_the_publisher_exits() {
    let dir = common::scratch(format!("switchboard-stream-exit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut publisher = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    publish(&dir, 1, publisher.id() as i32);
    let (_child, mut lines) = spawn_stream(&dir).await;
    assert_eq!(within(5, next_line(&mut lines)).await["version"], 1);
    publisher.kill().unwrap();
    publisher.wait().unwrap();
    let quiet = tokio::time::timeout(Duration::from_secs(12), lines.next_line()).await;
    assert!(quiet.is_err(), "wrote {quiet:?} after the publisher exited");
}

async fn next_line(lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>) -> Value {
    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
}

#[test]
fn should_leave_remote_rows_out_when_building_a_snapshot_line() {
    let mut v = view(1);
    v["targets"]
        .as_array_mut()
        .unwrap()
        .push(json!({"pid": 9, "remote": true, "host": "beta"}));
    let line: Value = serde_json::from_str(&stream::snapshot_line(&v, "alpha", true)).unwrap();
    assert_eq!(line["targets"].as_array().unwrap().len(), 1);
}

#[test]
fn should_stay_under_the_line_limit_when_the_snapshot_is_oversized() {
    let mut v = view(1);
    let row = json!({"pid": 1, "title": "x".repeat(4000)});
    v["targets"] = Value::Array(vec![row; 600]);
    let line = stream::snapshot_line(&v, "alpha", true);
    assert!(line.len() <= MAX_LINE);
    let parsed: Value = serde_json::from_str(&line).unwrap();
    let kept = parsed["targets"].as_array().unwrap().len();
    assert_eq!(parsed["omitted"].as_u64().unwrap() as usize, 600 - kept);
    assert!(!line.contains('\n'));
}

#[test]
fn should_write_a_single_line_when_the_title_contains_a_newline() {
    let mut v = view(1);
    v["targets"][0]["title"] = "a\nb".into();
    assert!(!stream::snapshot_line(&v, "alpha", true).contains('\n'));
}

#[test]
fn should_mark_only_local_rows_that_are_reattachable_when_marking_a_view() {
    let mut view = json!({"targets": [
        {"pid": 1, "starttime": 10},
        {"pid": 2, "starttime": 20},
        {"pid": 1, "starttime": 10, "remote": true},
        {"pid": "x", "starttime": 10},
        {"starttime": 10},
    ]});
    let mut asked = Vec::new();
    stream::mark_reattach(&mut view, &mut |pid, starttime| {
        asked.push((pid, starttime));
        pid == 1
    });
    assert_eq!(asked, [(1, 10), (2, 20)]);
    let marks: Vec<Value> = view["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["reattach"].clone())
        .collect();
    assert_eq!(
        marks,
        [
            json!(true),
            Value::Null,
            Value::Null,
            Value::Null,
            Value::Null
        ]
    );
}

#[test]
fn should_leave_the_view_alone_when_it_has_no_targets() {
    let mut view = json!({"v": 2});
    stream::mark_reattach(&mut view, &mut |_, _| true);
    assert_eq!(view, json!({"v": 2}));
}

#[test]
fn should_mark_lines_forced_only_when_the_flag_is_set() {
    let v = view(1);
    let on: Value = serde_json::from_str(&stream::snapshot_line(&v, "alpha", true)).unwrap();
    let off: Value = serde_json::from_str(&stream::snapshot_line(&v, "alpha", false)).unwrap();
    assert_eq!(on["forced"], true);
    assert!(off.get("forced").is_none());
    let beat_on: Value = serde_json::from_str(&stream::heartbeat_line("alpha", 1, true)).unwrap();
    let beat_off: Value = serde_json::from_str(&stream::heartbeat_line("alpha", 1, false)).unwrap();
    assert_eq!(beat_on["forced"], true);
    assert!(beat_off.get("forced").is_none());
}
