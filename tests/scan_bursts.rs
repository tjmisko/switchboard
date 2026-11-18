mod common;

use serde_json::json;
use std::io::Write;
use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, ChildObservation, Event, EventKind, Hook, ToolWait},
    model::live::LiveView,
    scan::Scanner,
};

struct Fixture {
    dir: std::path::PathBuf,
    root: std::path::PathBuf,
    child: std::path::PathBuf,
    view: LiveView,
}

fn fixture(tag: &str) -> Fixture {
    let dir = common::scratch(format!("switchboard-scan-bursts-{tag}-{}", std::process::id()));
    let project = dir.join("-tmp-project");
    let children = project.join("session/subagents");
    std::fs::create_dir_all(&children).unwrap();
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
    };
    let key = process.process_key();
    let mut board = Switchboard::new();
    board.apply(Event { at: 1, kind: EventKind::ProcessDetect(process) });
    board.apply(Event {
        at: 2,
        kind: EventKind::Hook(Hook {
            key: Some(key.into()),
            session: "session".into(),
            writer: "".into(),
            correlation: None,
            action: Action::RunStart,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            background: false,
        }),
    });
    let root = project.join("session.jsonl");
    let child = children.join("agent-kid.jsonl");
    std::fs::write(&root, "").unwrap();
    std::fs::write(&child, "").unwrap();
    std::fs::write(children.join("agent-kid.meta.json"), "{\"agentType\":\"implementer\"}").unwrap();
    let view = LiveView::new(&board, 1, 2);
    Fixture { dir, root, child, view }
}

fn append(path: &std::path::Path, rows: &[serde_json::Value]) {
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
}

fn stamp(minutes: i64) -> String {
    chrono::DateTime::from_timestamp_millis(1_794_909_600_000 + minutes * 60_000).unwrap().to_rfc3339()
}

fn ms(minutes: i64) -> i64 {
    1_794_909_600_000 + minutes * 60_000
}

fn inbound(minutes: i64) -> serde_json::Value {
    json!({"type": "user", "timestamp": stamp(minutes), "message": {"content": "go"}})
}

fn model(minutes: i64) -> serde_json::Value {
    json!({"type": "assistant", "timestamp": stamp(minutes), "message": {"stop_reason": null, "content": []}})
}

fn end_turn(minutes: i64) -> serde_json::Value {
    json!({"type": "assistant", "timestamp": stamp(minutes), "message": {"stop_reason": "end_turn", "content": []}})
}

fn bash(minutes: i64, id: &str) -> serde_json::Value {
    json!({"type": "assistant", "timestamp": stamp(minutes), "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": id, "name": "Bash", "input": {}}]}})
}

fn result(minutes: i64, id: &str) -> serde_json::Value {
    json!({"type": "user", "timestamp": stamp(minutes), "message": {"content": [
        {"type": "tool_result", "tool_use_id": id, "content": "ok"}]}})
}

fn children(events: &[Event]) -> Vec<(i64, Option<i64>)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ChildObserved(ChildObservation { start, end, .. }) => Some((*start, *end)),
            _ => None,
        })
        .collect()
}

fn waits(events: &[Event]) -> Vec<(String, i64, Option<i64>)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::ToolWaitObserved(ToolWait { writer, start, end, .. }) => Some((writer.clone(), *start, *end)),
            _ => None,
        })
        .collect()
}

#[test]
fn should_emit_a_closed_burst_and_a_new_one_when_a_subagent_resumes_after_hours() {
    let f = fixture("resume");
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&f.dir, &f.view.targets, ms(0)).is_empty());
    append(&f.child, &[inbound(0), model(5), end_turn(12)]);
    let first = scanner.scan(&f.dir, &f.view.targets, ms(12));
    assert_eq!(children(&first), vec![(ms(0), None)]);
    let settled = scanner.scan(&f.dir, &f.view.targets, ms(14));
    assert_eq!(children(&settled), vec![(ms(0), Some(ms(12)))]);
    assert!(scanner.scan(&f.dir, &f.view.targets, ms(30)).is_empty());
    append(&f.child, &[inbound(195), model(197)]);
    let resumed = scanner.scan(&f.dir, &f.view.targets, ms(197));
    assert_eq!(children(&resumed), vec![(ms(195), None)]);
}

#[test]
fn should_emit_a_root_tool_wait_when_a_bash_call_runs_long() {
    let f = fixture("root-wait");
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&f.dir, &f.view.targets, ms(0)).is_empty());
    append(&f.root, &[inbound(0), bash(1, "toolu_a")]);
    let running = scanner.scan(&f.dir, &f.view.targets, ms(3));
    assert_eq!(waits(&running), vec![(String::new(), ms(1), None)]);
    append(&f.root, &[result(9, "toolu_a"), end_turn(10)]);
    let finished = scanner.scan(&f.dir, &f.view.targets, ms(10));
    assert_eq!(waits(&finished), vec![(String::new(), ms(1), Some(ms(9)))]);
    assert!(children(&finished).is_empty());
}

#[test]
fn should_attribute_a_subagent_tool_wait_to_the_subagent_when_it_runs_bash() {
    let f = fixture("child-wait");
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&f.dir, &f.view.targets, ms(0)).is_empty());
    append(&f.child, &[inbound(0), bash(1, "toolu_b"), result(4, "toolu_b"), end_turn(5)]);
    let events = scanner.scan(&f.dir, &f.view.targets, ms(5));
    assert_eq!(waits(&events), vec![("kid".to_string(), ms(1), Some(ms(4)))]);
}
