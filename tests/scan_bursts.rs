mod common;

use serde_json::json;
use std::io::Write;
use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, ChildObservation, Event, EventKind, Hook, ToolCall, ToolWait},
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
    let dir = common::scratch(format!(
        "switchboard-scan-bursts-{tag}-{}",
        std::process::id()
    ));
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
        parent: None,
    };
    let key = process.process_key();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process),
    });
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
            model: None,
            provider: None,
            agent_type: None,
        }),
    });
    let root = project.join("session.jsonl");
    let child = children.join("agent-kid.jsonl");
    std::fs::write(&root, "").unwrap();
    std::fs::write(&child, "").unwrap();
    std::fs::write(
        children.join("agent-kid.meta.json"),
        "{\"agentType\":\"implementer\"}",
    )
    .unwrap();
    let view = LiveView::new(&board, 1, 2);
    Fixture {
        dir,
        root,
        child,
        view,
    }
}

fn append(path: &std::path::Path, rows: &[serde_json::Value]) {
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    for row in rows {
        writeln!(file, "{row}").unwrap();
    }
}

fn stamp(minutes: i64) -> String {
    chrono::DateTime::from_timestamp_millis(1_794_909_600_000 + minutes * 60_000)
        .unwrap()
        .to_rfc3339()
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
            EventKind::ToolWaitObserved(ToolWait {
                writer, start, end, ..
            }) => Some((writer.clone(), *start, *end)),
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
    append(
        &f.child,
        &[
            inbound(0),
            bash(1, "toolu_b"),
            result(4, "toolu_b"),
            end_turn(5),
        ],
    );
    let events = scanner.scan(&f.dir, &f.view.targets, ms(5));
    assert_eq!(
        waits(&events),
        vec![("kid".to_string(), ms(1), Some(ms(4)))]
    );
}

fn backgrounded(minutes: i64, id: &str, task: &str) -> serde_json::Value {
    json!({"type": "user", "timestamp": stamp(minutes), "message": {"content": [
        {"type": "tool_result", "tool_use_id": id, "content": "started"}]},
        "toolUseResult": {"backgroundTaskId": task}})
}

fn closed_children(events: &[Event]) -> Vec<(i64, i64)> {
    children(events)
        .into_iter()
        .filter_map(|(start, end)| Some((start, end?)))
        .collect()
}

fn closed_waits(events: &[Event]) -> Vec<(i64, i64)> {
    waits(events)
        .into_iter()
        .filter_map(|(_, start, end)| Some((start, end?)))
        .collect()
}

#[test]
fn should_give_the_same_events_when_entries_are_compacted_between_passes_as_when_read_at_once() {
    let rows: Vec<Vec<serde_json::Value>> = (0..8)
        .map(|n| {
            let base = n * 40;
            vec![
                inbound(base),
                bash(base + 1, &format!("toolu_{n}")),
                result(base + 5, &format!("toolu_{n}")),
                end_turn(base + 6),
            ]
        })
        .collect();
    let compacted = fixture("compacted");
    let mut scanner = Scanner::default();
    assert!(
        scanner
            .scan(&compacted.dir, &compacted.view.targets, ms(0))
            .is_empty()
    );
    let mut events = Vec::new();
    for (n, chunk) in rows.iter().enumerate() {
        for row in chunk {
            append(&compacted.child, std::slice::from_ref(row));
            events.extend(scanner.scan(
                &compacted.dir,
                &compacted.view.targets,
                ms(n as i64 * 40 + 6),
            ));
        }
        events.extend(scanner.scan(
            &compacted.dir,
            &compacted.view.targets,
            ms(n as i64 * 40 + 30),
        ));
    }
    events.extend(scanner.scan(&compacted.dir, &compacted.view.targets, ms(400)));

    let whole = fixture("whole");
    let mut once = Scanner::default();
    assert!(once.scan(&whole.dir, &whole.view.targets, ms(0)).is_empty());
    for chunk in &rows {
        append(&whole.child, chunk);
    }
    let all = once.scan(&whole.dir, &whole.view.targets, ms(400));

    let mut expected_children = closed_children(&all);
    let mut expected_waits = closed_waits(&all);
    let mut seen_children = closed_children(&events);
    let mut seen_waits = closed_waits(&events);
    expected_children.sort();
    expected_waits.sort();
    seen_children.sort();
    seen_waits.sort();
    assert_eq!(expected_children.len(), 8);
    assert_eq!(expected_waits.len(), 8);
    assert_eq!(seen_children, expected_children);
    assert_eq!(seen_waits, expected_waits);
}

#[test]
fn should_close_a_background_wait_when_a_late_task_done_arrives_after_compaction() {
    let f = fixture("late-done");
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&f.dir, &f.view.targets, ms(0)).is_empty());
    append(
        &f.child,
        &[
            inbound(0),
            bash(1, "toolu_a"),
            backgrounded(2, "toolu_a", "bg1"),
            end_turn(3),
        ],
    );
    scanner.scan(&f.dir, &f.view.targets, ms(3));
    append(&f.child, &[inbound(30), model(31), end_turn(32)]);
    scanner.scan(&f.dir, &f.view.targets, ms(32));
    append(&f.child, &[inbound(60), model(61), end_turn(62)]);
    scanner.scan(&f.dir, &f.view.targets, ms(63));
    let done = json!({"type": "user", "timestamp": stamp(50), "message": {"content":
        "<task-notification><task-id>bg1</task-id><status>completed</status></task-notification>"}});
    append(&f.child, &[done]);
    let events = scanner.scan(&f.dir, &f.view.targets, ms(70));
    assert!(
        closed_waits(&events).contains(&(ms(1), ms(50))),
        "{:?}",
        waits(&events)
    );
}

fn bash_with(minutes: i64, id: &str, command: &str) -> serde_json::Value {
    json!({"type": "assistant", "timestamp": stamp(minutes), "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": command, "description": "why"}}]}})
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
fn should_emit_a_call_once_when_it_closes_and_not_while_it_runs() {
    let f = fixture("call-once");
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&f.dir, &f.view.targets, ms(0)).is_empty());
    append(
        &f.root,
        &[inbound(0), bash_with(1, "toolu_a", "cd x && cargo test")],
    );
    assert!(calls(&scanner.scan(&f.dir, &f.view.targets, ms(3))).is_empty());
    append(&f.root, &[result(9, "toolu_a"), end_turn(10)]);
    let closed = calls(&scanner.scan(&f.dir, &f.view.targets, ms(10)));
    assert_eq!(closed.len(), 1);
    assert_eq!(
        (closed[0].writer.as_str(), closed[0].id.as_str()),
        ("", "toolu_a")
    );
    assert_eq!((closed[0].start, closed[0].end), (ms(1), ms(9)));
    assert_eq!(
        (
            closed[0].command.as_str(),
            closed[0].description.as_str(),
            closed[0].category.as_str()
        ),
        ("cd x && cargo test", "why", "cargo test")
    );
    assert!(calls(&scanner.scan(&f.dir, &f.view.targets, ms(11))).is_empty());
    assert!(calls(&scanner.scan(&f.dir, &f.view.targets, ms(200))).is_empty());
}

#[test]
fn should_attribute_a_call_to_the_subagent_when_it_runs_bash() {
    let f = fixture("call-child");
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&f.dir, &f.view.targets, ms(0)).is_empty());
    append(
        &f.child,
        &[
            inbound(0),
            bash_with(1, "toolu_b", "npm run build"),
            result(4, "toolu_b"),
            end_turn(5),
        ],
    );
    let got = calls(&scanner.scan(&f.dir, &f.view.targets, ms(5)));
    assert_eq!(got.len(), 1);
    assert_eq!(
        (got[0].writer.as_str(), got[0].category.as_str()),
        ("kid", "npm run")
    );
}

#[test]
fn should_not_emit_a_call_when_the_bash_call_is_short() {
    let f = fixture("call-short");
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&f.dir, &f.view.targets, ms(0)).is_empty());
    append(
        &f.root,
        &[
            inbound(0),
            bash_with(1, "toolu_a", "ls"),
            json!({"type": "user", "timestamp": stamp(1), "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "ok"}]}}),
            end_turn(2),
        ],
    );
    assert!(calls(&scanner.scan(&f.dir, &f.view.targets, ms(3))).is_empty());
}

#[test]
fn should_emit_a_background_call_once_when_its_task_finishes() {
    let f = fixture("call-background");
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&f.dir, &f.view.targets, ms(0)).is_empty());
    append(
        &f.root,
        &[
            inbound(0),
            bash_with(1, "toolu_a", "cargo build"),
            backgrounded(1, "toolu_a", "bg1"),
            end_turn(2),
        ],
    );
    assert!(calls(&scanner.scan(&f.dir, &f.view.targets, ms(5))).is_empty());
    append(
        &f.root,
        &[
            json!({"type": "user", "timestamp": stamp(20), "message": {"content": "<task-notification><task-id>bg1</task-id></task-notification>"}}),
            end_turn(21),
        ],
    );
    let got = calls(&scanner.scan(&f.dir, &f.view.targets, ms(21)));
    assert_eq!(got.len(), 1);
    assert_eq!((got[0].start, got[0].end), (ms(1), ms(20)));
    assert!(calls(&scanner.scan(&f.dir, &f.view.targets, ms(40))).is_empty());
}
