mod common;

use switchboard::{
    Harness,
    board,
    model::events::Place,
    feed,
    model::live::{LiveView, Target},
    model::location::Location,
    present::{self, Feed, Projects},
    process::{ProcessKey, key_for_pid},
    model::status::Status,
    waybar,
};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = common::scratch(format!("switchboard-present-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn cells_of(view: &Value) -> Vec<present::Cell> {
    present::cells(&Feed::from_json(view), &Projects::default(), 0)
}

#[tokio::test]
async fn should_read_back_every_field_the_daemon_writes_when_a_row_goes_through_live_json() {
    let dir = scratch("roundtrip");
    let path = dir.join("live.json");
    let key = ProcessKey { pid: 4242, starttime: 77, boot: 9 };
    let target = Target {
        key: key.into(),
        location: Some(Location::Tty(5)),
        title: "fix the parser".into(),
        project: "demo".into(),
        session: Some("s1".into()),
        observed_at: 1_000,
        status: Status::Permission,
        suspended: true,
        status_since: 2_000,
        harness: Harness::Codex,
        cwd: Some("/work/demo".into()),
        children: 3,
        children_seen: 4,
        place: Some(Place { workspace: 2, x: 0, y: 0, tab: 0, col: 0, row: 0 }),
        provider: None,
        model: None,
        subagents: Vec::new(),
        waiting_on: Vec::new(),
        services: Vec::new(),
        parent: None,
    };
    let (_views, receiver) = tokio::sync::watch::channel(Arc::new(LiveView {
        version: 11,
        generated_at: 5,
        targets: vec![target],
        omitted: 0,
    }));
    let (_focus, focus_rx) = tokio::sync::watch::channel(switchboard::model::events::Focus::Local(key.into()));
    let task = tokio::spawn(feed::publish(receiver, focus_rx, path.clone()));
    let read = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            if let Ok(feed) = present::read(&path) {
                break feed;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    task.abort();
    let me = key_for_pid(std::process::id() as i32).unwrap();
    assert_eq!(read.version, 11);
    assert_eq!(read.publisher, Some(me));
    let row = &read.rows[0];
    assert_eq!(row.selector, format!("boot:{:032x}:pid:4242:start:77", 9));
    assert_eq!(row.title, "fix the parser");
    assert_eq!(row.project, "demo");
    assert_eq!(row.cwd, "/work/demo");
    assert_eq!(row.agent, "codex");
    assert_eq!(row.status, Status::Permission);
    assert!(row.suspended && row.focused && row.navigable && !row.stale);
    assert_eq!(row.pid, Some(4242));
    assert_eq!(row.observed_at, Some(1_000));
    assert_eq!(row.status_since, Some(2_000));
    assert_eq!(row.children, 3);
    assert_eq!(row.workspace, Some(2));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn should_give_the_waybar_slot_and_the_menu_bar_chip_the_same_label_for_a_row() {
    let view = json!({"targets":[{"boot":"00000000000000000000000000000001", "pid":42, "starttime":100,
        "title":"fix <the> parser", "project":"demo & co", "agent":"claude", "cwd":"/nonexistent/demo",
        "status":1, "tty":1, "observed_at":0}]});
    let cells = cells_of(&view);
    let slot: Value = serde_json::from_str(&switchboard::bar::format::waybar::slots(&cells, 100_000.)[0]).unwrap();
    let text = slot["text"].as_str().unwrap();
    let unmarked = text
        .replace("<span size='90%'><b>", "")
        .replace("</b>", "")
        .replace("</span>", "")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&");
    let session = &board::model(&cells, true).sessions[0];
    assert_eq!(unmarked, session.label);
    assert_eq!(unmarked, session.short);
    assert_eq!(unmarked, cells[0].label);
}

#[test]
fn should_dim_a_cell_when_its_row_is_suspended_or_stale() {
    let row = |extra: Value| {
        let mut row = json!({"boot":"b", "pid":1, "starttime":1, "title":"t", "project":"p", "status":1});
        for (key, value) in extra.as_object().unwrap() {
            row[key] = value.clone();
        }
        row
    };
    let dims = |extra: Value| cells_of(&json!({"targets":[row(extra)]}))[0].dim;
    assert!(dims(json!({"suspended": true})));
    assert!(dims(json!({"stale": true})));
    assert!(dims(json!({"status": 5})));
    assert!(!dims(json!({})));
    assert!(!dims(json!({"suspended": "true", "stale": 1})));
}

#[test]
fn should_read_an_unknown_status_number_as_unknown_rather_than_fail_the_feed() {
    let dir = scratch("unknown-status");
    let path = dir.join("live.json");
    let view = json!({"version": 3, "targets":[
        {"boot":"b", "pid":1, "starttime":1, "title":"t", "project":"p", "status":99},
        {"boot":"b", "pid":2, "starttime":1, "title":"t", "project":"q", "status":"working"},
        {"boot":"b", "pid":3, "starttime":1, "title":"t", "project":"r", "status":3}]});
    std::fs::write(&path, view.to_string()).unwrap();
    let feed = present::read(&path).unwrap();
    let statuses: Vec<_> = feed.rows.iter().map(|row| row.status).collect();
    assert_eq!(statuses, [Status::Unknown, Status::Unknown, Status::Permission]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn should_fail_the_read_with_invalid_data_when_the_feed_is_not_json() {
    let dir = scratch("not-json");
    let path = dir.join("live.json");
    std::fs::write(&path, "{not json").unwrap();
    assert_eq!(present::read(&path).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(
        present::read(&dir.join("missing.json")).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn should_treat_the_bar_as_visible_when_no_hidden_flag_path_is_set() {
    assert!(waybar::visible(None));
    let dir = scratch("hidden-flag");
    let flag = dir.join("waybar-hidden");
    assert!(waybar::visible(Some(&flag)));
    std::fs::write(&flag, "").unwrap();
    assert!(!waybar::visible(Some(&flag)));
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(target_os = "linux")]
#[test]
fn should_look_for_no_extra_kitty_socket_when_no_template_is_set() {
    use switchboard::terminal::kitty_socket_candidate;
    assert_eq!(kitty_socket_candidate(None, 7), None);
    assert_eq!(kitty_socket_candidate(Some(""), 7), None);
    assert_eq!(
        kitty_socket_candidate(Some("/run/user/1/kitty-{pid}"), 7),
        Some("/run/user/1/kitty-7".into())
    );
}
