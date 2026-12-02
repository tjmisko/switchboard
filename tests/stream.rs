use switchboard::stream::{self, MAX_LINE};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, BufReader};

fn view(version: u64) -> Value {
    json!({"v": 2, "version": version, "generated_at": 1, "omitted": 0,
        "publisher_pid": 1, "publisher_started": 2, "publisher_boot": "00000000000000000000000000000001",
        "targets": [{"pid": 42, "starttime": 100, "boot": "00000000000000000000000000000001", "title": "t", "project": "p", "status": 2}]})
}

type Shared = Arc<Mutex<Option<Value>>>;

fn start(shared: &Shared) -> tokio::io::Lines<BufReader<tokio::io::DuplexStream>> {
    let (writer, reader) = tokio::io::duplex(1 << 21);
    let shared = shared.clone();
    tokio::spawn(stream::stream(
        move || shared.lock().unwrap().clone(),
        "alpha",
        true,
        writer,
        Duration::from_millis(250),
        Duration::from_secs(10),
    ));
    BufReader::new(reader).lines()
}

async fn next(lines: &mut tokio::io::Lines<BufReader<tokio::io::DuplexStream>>) -> Value {
    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
}

#[tokio::test(start_paused = true)]
async fn should_write_one_complete_snapshot_per_line_when_the_view_changes() {
    let shared: Shared = Arc::new(Mutex::new(Some(view(1))));
    let mut lines = start(&shared);
    let first = next(&mut lines).await;
    assert_eq!(first["version"], 1);
    assert_eq!(first["hostname"], "alpha");
    assert_eq!(first["targets"].as_array().unwrap().len(), 1);
    *shared.lock().unwrap() = Some(view(2));
    assert_eq!(next(&mut lines).await["version"], 2);
}

#[tokio::test(start_paused = true)]
async fn should_not_repeat_a_snapshot_when_the_view_is_unchanged() {
    let shared: Shared = Arc::new(Mutex::new(Some(view(1))));
    let mut lines = start(&shared);
    next(&mut lines).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    *shared.lock().unwrap() = Some(view(2));
    assert_eq!(next(&mut lines).await["version"], 2);
}

#[tokio::test(start_paused = true)]
async fn should_write_a_heartbeat_when_ten_seconds_pass_without_a_change() {
    let shared: Shared = Arc::new(Mutex::new(Some(view(1))));
    let mut lines = start(&shared);
    next(&mut lines).await;
    let beat = next(&mut lines).await;
    assert_eq!(beat["heartbeat"], true);
    assert_eq!(beat["hostname"], "alpha");
    assert!(beat.get("targets").is_none());
}

#[tokio::test(start_paused = true)]
async fn should_not_heartbeat_when_the_published_view_is_unavailable() {
    let shared: Shared = Arc::new(Mutex::new(None));
    let mut lines = start(&shared);
    tokio::time::sleep(Duration::from_secs(60)).await;
    *shared.lock().unwrap() = Some(view(3));
    assert_eq!(next(&mut lines).await["version"], 3);
}

#[test]
fn should_leave_remote_rows_out_when_building_a_snapshot_line() {
    let mut v = view(1);
    v["targets"].as_array_mut().unwrap().push(json!({"pid": 9, "remote": true, "host": "beta"}));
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
    let marks: Vec<Value> = view["targets"].as_array().unwrap().iter().map(|t| t["reattach"].clone()).collect();
    assert_eq!(marks, [json!(true), Value::Null, Value::Null, Value::Null, Value::Null]);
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
