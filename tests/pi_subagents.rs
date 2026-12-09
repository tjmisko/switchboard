#![cfg(feature = "history")]
mod common;

use serde_json::json;
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use switchboard::{
    Harness, Process, Switchboard,
    backfill::{BackfillRequest, emit},
    history,
    model::events::{Action, ChildObservation, Event, EventKind, Hook, ToolCall, Usage},
    model::live::LiveView,
    pi::paths,
    process::ProcessKey,
    scan::Scanner,
};

const SESSION: &str = "019aaaaa-0000-7000-8000-000000000002";
const CHILD: &str = "019aaaaa-0000-7000-8000-00000000000c";
const FILE: &str = "2026-11-05T12-00-00-000Z_019aaaaa-0000-7000-8000-000000000002.jsonl";
const CHILD_FILE: &str = "2026-11-05T12-01-00-000Z_019aaaaa-0000-7000-8000-00000000000c.jsonl";
const FIXTURE: &str = include_str!("fixtures/pi/session.jsonl");
const KEY: ProcessKey = ProcessKey {
    pid: 42,
    starttime: 7,
    boot: 1,
};
const NOON: i64 = 1_793_880_000_000;

fn child_lines() -> Vec<String> {
    child_lines_at(NOON)
}

fn child_lines_at(base: i64) -> Vec<String> {
    let time = |offset: i64| {
        chrono::DateTime::from_timestamp_millis(base + offset)
            .unwrap()
            .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
    };
    let entry = |id: &str, offset: i64, message: serde_json::Value| {
        json!({"type": "message", "id": id, "parentId": null, "timestamp": time(offset), "message": message})
            .to_string()
    };
    let usage = |input: u64, cost: f64| json!({"input": input, "output": 20, "cacheRead": 0, "cacheWrite": 0, "cost": {"total": cost}});
    vec![
        json!({"type": "session", "version": 3, "id": CHILD, "timestamp": time(60_000), "cwd": "/home/user/project"}).to_string(),
        json!({"type": "session_info", "id": "c1", "parentId": null, "timestamp": time(60_100), "name": "implementer: Write the parser"}).to_string(),
        entry("c2", 61_000, json!({"role": "user", "content": [{"type": "text", "text": "Task: write the parser"}], "timestamp": base + 61_000})),
        entry("c3", 90_000, json!({"role": "assistant", "content": [{"type": "toolCall", "id": "toolu_kid", "name": "bash", "arguments": {"command": "cargo build"}}], "provider": "anthropic", "model": "claude-haiku-4-5", "responseId": "msg_kid_one", "stopReason": "toolUse", "usage": usage(100, 0.5), "timestamp": base + 90_000})),
        entry("c4", 210_000, json!({"role": "toolResult", "toolCallId": "toolu_kid", "toolName": "bash", "content": [{"type": "text", "text": "ok"}], "isError": false, "timestamp": base + 210_000})),
        entry("c5", 240_000, json!({"role": "assistant", "content": [{"type": "text", "text": "Done."}], "provider": "anthropic", "model": "claude-haiku-4-5", "responseId": "msg_kid_two", "stopReason": "stop", "usage": usage(200, 0.25), "timestamp": base + 240_000})),
    ]
}

fn dir(name: &str) -> PathBuf {
    let dir = common::scratch(format!(
        "switchboard-pi-subagents-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, lines: &[impl AsRef<str>]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    for line in lines {
        writeln!(file, "{}", line.as_ref()).unwrap();
    }
}

fn parent(base: &Path) -> PathBuf {
    let path = base.join("--home-user-project--").join(FILE);
    write(&path, &FIXTURE.lines().collect::<Vec<_>>());
    path
}

fn child_path(parent: &Path) -> PathBuf {
    parent.with_extension("").join("subagents").join(CHILD_FILE)
}

fn backfilled(path: &Path) -> Vec<Event> {
    let request = BackfillRequest {
        harness: switchboard::Harness::Pi,
        key: KEY,
        session: SESSION.into(),
        dir: path.to_path_buf(),
        run: None,
    };
    let mut events = Vec::new();
    emit(&request, &mut |event| events.push(event));
    events
}

fn usage(events: &[Event]) -> Vec<Usage> {
    let mut out: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::Usage(usage) => Some(usage.clone()),
            _ => None,
        })
        .collect();
    out.sort_by(|a, b| a.message.cmp(&b.message));
    out
}

fn observed(events: &[Event]) -> Vec<ChildObservation> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ChildObserved(child) => Some(child.clone()),
            _ => None,
        })
        .collect()
}

fn calls(events: &[Event]) -> Vec<ToolCall> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ToolCallObserved(call) => Some(call.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn should_list_saved_child_sessions_by_id_when_they_sit_beside_the_parent() {
    let base = dir("paths");
    let path = parent(&base);
    let subagents = path.with_extension("").join("subagents");
    write(&child_path(&path), &child_lines());
    write(&subagents.join("notes.txt"), &["x"]);
    write(
        &subagents.join("2026-11-05T12-00-00-000Z_bad.id.jsonl"),
        &["{}"],
    );
    write(&subagents.join("nounderscore.jsonl"), &["{}"]);
    assert_eq!(
        paths::children(&path),
        [(CHILD.to_string(), child_path(&path))]
    );
    assert!(paths::children(&base.join("missing.jsonl")).is_empty());
}

#[test]
fn should_restore_a_child_with_its_label_span_usage_and_calls_when_backfilling_a_pi_session() {
    let path = parent(&dir("backfill"));
    write(&child_path(&path), &child_lines());
    let events = backfilled(&path);
    let kids: Vec<_> = observed(&events)
        .into_iter()
        .map(|c| (c.id, c.label, c.start - NOON, c.end.map(|end| end - NOON)))
        .collect();
    assert_eq!(
        kids,
        [(
            CHILD.to_string(),
            "implementer: Write the parser".to_string(),
            61_000,
            Some(240_000)
        )]
    );
    assert!(
        usage(&events)
            .iter()
            .all(|u| u.child.as_deref() == u.message.starts_with(CHILD).then_some(CHILD))
    );
    let child_usage: Vec<_> = usage(&events)
        .into_iter()
        .filter(|u| u.message.starts_with(CHILD))
        .map(|u| (u.message, u.session, u.at - NOON, u.cost_micros))
        .collect();
    assert_eq!(
        child_usage,
        [
            (
                format!("{CHILD}:msg_kid_one"),
                SESSION.to_string(),
                90_000,
                Some(500_000)
            ),
            (
                format!("{CHILD}:msg_kid_two"),
                SESSION.to_string(),
                240_000,
                Some(250_000)
            ),
        ]
    );
    let kid_calls: Vec<_> = calls(&events)
        .into_iter()
        .filter(|call| call.writer == CHILD)
        .map(|call| (call.id, call.command))
        .collect();
    assert_eq!(kid_calls, [("toolu_kid".into(), "cargo build".into())]);
}

#[test]
fn should_label_a_child_subagent_when_its_session_has_no_name() {
    let path = parent(&dir("unnamed"));
    let lines: Vec<_> = child_lines()
        .into_iter()
        .filter(|line| !line.contains("session_info"))
        .collect();
    write(&child_path(&path), &lines);
    let labels: Vec<_> = observed(&backfilled(&path))
        .into_iter()
        .map(|c| c.label)
        .collect();
    assert_eq!(labels, ["subagent"]);
}

fn pi_board() -> Switchboard {
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Pi,
        cwd: Some("/home/user/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 7,
        boot: 1,
        parent: None,
    };
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process),
    });
    board.apply(Event {
        at: 2,
        kind: EventKind::Hook(Hook {
            key: Some(KEY.into()),
            session: SESSION.into(),
            writer: String::new(),
            correlation: None,
            action: Action::RunStart,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    });
    board
}

fn live_view() -> LiveView {
    LiveView::new(&pi_board(), 1, 2)
}

#[test]
fn should_send_child_usage_and_calls_but_leave_the_span_to_the_hook_when_scanning_a_live_child() {
    let base = dir("scan");
    let path = parent(&base);
    let view = live_view();
    let mut scanner = Scanner::default();
    scanner.pi(&base, &view.targets, NOON + 30_000);
    let lines = child_lines();
    write(&child_path(&path), &lines[..4]);
    let first = scanner.pi(&base, &view.targets, NOON + 100_000);
    assert_eq!(
        usage(&first)
            .into_iter()
            .map(|u| u.message)
            .collect::<Vec<_>>(),
        [format!("{CHILD}:msg_kid_one")]
    );
    write(&child_path(&path), &lines[4..]);
    let next = scanner.pi(&base, &view.targets, NOON + 300_000);
    assert_eq!(
        usage(&next)
            .into_iter()
            .map(|u| u.message)
            .collect::<Vec<_>>(),
        [format!("{CHILD}:msg_kid_two")]
    );
    assert!(observed(&first).is_empty() && observed(&next).is_empty());
    assert_eq!(
        calls(&next)
            .into_iter()
            .map(|c| (c.writer, c.id))
            .collect::<Vec<_>>(),
        [(CHILD.to_string(), "toolu_kid".to_string())]
    );
    assert!(usage(&scanner.pi(&base, &view.targets, NOON + 310_000)).is_empty());
}

fn db(name: &str) -> (PathBuf, rusqlite::Connection) {
    let root = dir(name);
    let mut conn = history::open(&root.join("history.sqlite")).unwrap();
    conn.execute(
        "INSERT INTO harness_sessions (session, harness, project, title, first_seen, last_seen)
        VALUES (?1, 'pi', 'project', 'title', ?2, ?2)",
        rusqlite::params![SESSION, NOON],
    )
    .unwrap();
    history::write_settled(
        &mut conn,
        &switchboard::settled::Settled {
            runs: vec![switchboard::settled::RunRow {
                key: KEY.into(),
                session: SESSION.into(),
                start: NOON,
                end: NOON + 320_000,
                status: 1,
            }],
            ..Default::default()
        },
    )
    .unwrap();
    (root, conn)
}

#[test]
fn should_restore_pi_children_with_start_end_label_and_usage_when_rebuilding_history() {
    let (root, mut conn) = db("rebuild");
    let sessions = root.join("sessions");
    let path = parent(&sessions);
    write(&child_path(&path), &child_lines());
    let mut report = history::rebuild::Report::default();
    let now = NOON + 86_400_000;
    switchboard::pi::rebuild::rebuild(&mut conn, &sessions, now, &mut report).unwrap();
    assert_eq!((report.sessions, report.children, report.bursts), (1, 1, 1));
    let rows: Vec<_> = history::read(&conn, 0, i64::MAX)
        .unwrap()
        .into_iter()
        .map(|row| (row.id, row.label, row.start - NOON, row.end - NOON))
        .collect();
    assert_eq!(
        rows,
        [(
            CHILD.to_string(),
            "implementer: Write the parser".to_string(),
            61_000,
            240_000
        )]
    );
    let stored = history::read_usage(&conn, 0, i64::MAX).unwrap();
    let mut ids: Vec<_> = stored.iter().map(|u| u.message.clone()).collect();
    ids.sort();
    assert_eq!(
        ids,
        [
            format!("{CHILD}:msg_kid_one"),
            format!("{CHILD}:msg_kid_two")
        ]
    );
    assert!(stored.iter().all(|u| u.key == KEY.into()));
    switchboard::pi::rebuild::rebuild(&mut conn, &sessions, now, &mut report).unwrap();
    assert_eq!(history::read(&conn, 0, i64::MAX).unwrap().len(), 1);
    assert_eq!(history::read_usage(&conn, 0, i64::MAX).unwrap().len(), 2);
}

#[test]
fn should_count_a_child_message_once_when_the_hook_and_a_backfill_both_report_it() {
    let (root, mut conn) = db("dedupe");
    let path = parent(&root.join("sessions"));
    write(&child_path(&path), &child_lines());
    let payload = json!({"session_id": SESSION, "message_id": format!("{CHILD}:msg_kid_one"),
        "model": "claude-haiku-4-5", "provider": "anthropic", "input_tokens": 100, "output_tokens": 20,
        "cost_total": 0.5});
    let live = switchboard::hook::parse(&payload, "Usage", Some(KEY), NOON + 91_000).unwrap();
    let mut reports: Vec<(i64, Usage)> = Vec::new();
    for event in std::iter::once(live).chain(backfilled(&path)) {
        if let EventKind::Usage(usage) = event.kind {
            reports.push((event.at, usage));
        }
    }
    history::write_usage(&mut conn, &reports).unwrap();
    let kid: Vec<_> = history::read_usage(&conn, 0, i64::MAX)
        .unwrap()
        .into_iter()
        .filter(|u| u.message.starts_with(CHILD))
        .collect();
    assert_eq!(kid.len(), 2);
}

#[test]
fn should_skip_sessions_of_other_harnesses_when_rebuilding_pi_children() {
    let (root, mut conn) = db("other");
    conn.execute("UPDATE harness_sessions SET harness = 'claude'", [])
        .unwrap();
    let sessions = root.join("sessions");
    let path = parent(&sessions);
    write(&child_path(&path), &child_lines());
    let mut report = history::rebuild::Report::default();
    switchboard::pi::rebuild::rebuild(&mut conn, &sessions, NOON + 86_400_000, &mut report)
        .unwrap();
    assert_eq!(report, history::rebuild::Report::default());
    assert!(history::read(&conn, 0, i64::MAX).unwrap().is_empty());
}

#[test]
fn should_leave_a_child_open_when_backfilling_while_it_still_works() {
    let path = parent(&dir("running"));
    let base = chrono::Utc::now().timestamp_millis() - 220_000;
    write(&child_path(&path), &child_lines_at(base)[..5]);
    let kids = observed(&backfilled(&path));
    assert_eq!(kids.len(), 1);
    assert_eq!(kids[0].end, None);
}

#[test]
fn should_close_a_recent_child_at_its_last_reply_when_backfilling_after_it_finished() {
    let path = parent(&dir("finished"));
    let base = chrono::Utc::now().timestamp_millis() - 245_000;
    write(&child_path(&path), &child_lines_at(base));
    let ends: Vec<_> = observed(&backfilled(&path))
        .into_iter()
        .map(|c| c.end.map(|end| end - base))
        .collect();
    assert_eq!(ends, [Some(240_000)]);
}

#[test]
fn should_escape_a_colon_in_a_child_response_id_when_reading_a_saved_child() {
    let path = parent(&dir("colon"));
    let lines: Vec<_> = child_lines()
        .into_iter()
        .map(|line| line.replace("msg_kid_one", "chatcmpl:1"))
        .collect();
    write(&child_path(&path), &lines);
    let ids: Vec<_> = usage(&backfilled(&path))
        .into_iter()
        .map(|u| u.message)
        .filter(|id| id.starts_with(CHILD))
        .collect();
    assert_eq!(
        ids,
        [
            format!("{CHILD}:chatcmpl:1"),
            format!("{CHILD}:msg_kid_two")
        ]
    );
}

#[test]
fn should_store_each_child_with_its_own_end_when_the_hook_reports_parallel_children_finishing_apart()
 {
    let (_root, mut conn) = db("ends");
    let mut board = pi_board();
    let report = |board: &mut Switchboard, id: &str, at: i64, end: Option<i64>| {
        let mut payload = json!({"session_id": SESSION, "agent_id": id, "label": format!("implementer {id}"),
            "start": NOON + 1_000, "last_activity": at, "blocking": true});
        if let Some(end) = end {
            payload["end"] = json!(end);
        }
        let event = switchboard::hook::parse(&payload, "ChildObserved", Some(KEY), at).unwrap();
        board.apply(event);
    };
    for id in ["call#0", "call#1", "call#2"] {
        report(&mut board, id, NOON + 1_000, None);
    }
    report(&mut board, "call#0", NOON + 5_000, Some(NOON + 5_000));
    report(&mut board, "call#1", NOON + 60_000, None);
    report(&mut board, "call#2", NOON + 9_000, Some(NOON + 9_000));
    report(&mut board, "call#1", NOON + 120_000, Some(NOON + 120_000));
    history::write(&mut conn, &board.take_closed()).unwrap();
    let mut rows: Vec<_> = history::read(&conn, 0, i64::MAX)
        .unwrap()
        .into_iter()
        .map(|row| (row.id, row.start - NOON, row.end - NOON))
        .collect();
    rows.sort();
    assert_eq!(
        rows,
        [
            ("call#0".to_string(), 1_000, 5_000),
            ("call#1".to_string(), 1_000, 120_000),
            ("call#2".to_string(), 1_000, 9_000),
        ]
    );
}
