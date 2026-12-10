mod common;

use serde_json::{Value, json};
use std::collections::HashMap;
use switchboard::{
    Harness, Process, Switchboard,
    claude::transcript::{call_details, lines, task_events},
    model::agents::AgentKey,
    model::events::{Action, Event, EventKind, Hook, TaskDeclared},
    model::live::LiveView,
    model::tasks::{EndReason, TaskId, TaskKind},
    process::ProcessKey,
    scan::Scanner,
};

const T: &str = "2026-11-17T10:00:00.000Z";
const AT: i64 = 1_794_909_600_000;
const NOW: i64 = AT + 60_000;

fn key() -> AgentKey {
    AgentKey::Process(ProcessKey {
        pid: 42,
        starttime: 7,
        boot: 1,
    })
}

fn raw(row: &Value) -> Vec<Event> {
    task_events(row, key(), "s", NOW, &mut HashMap::new())
}

fn slimmed(name: &str, rows: &[Value]) -> Vec<Event> {
    let path = common::scratch(format!(
        "switchboard-transcript-tasks-{name}-{}.jsonl",
        std::process::id()
    ));
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    std::fs::write(&path, text).unwrap();
    let mut out = Vec::new();
    let mut calls = HashMap::new();
    lines(&path, 0, |value| {
        out.extend(task_events(&value, key(), "s", NOW, &mut calls))
    });
    out
}

fn both(name: &str, row: Value) -> Vec<Event> {
    let direct = raw(&row);
    let read = slimmed(name, &[row]);
    assert_eq!(format!("{direct:?}"), format!("{read:?}"));
    for event in &direct {
        let bytes = switchboard::wire::encode(event).unwrap();
        assert_eq!(
            format!("{event:?}"),
            format!("{:?}", switchboard::wire::decode(&bytes).unwrap())
        );
    }
    direct
}

fn started(events: &[Event]) -> Vec<TaskDeclared> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::TaskStarted(task) => Some(task.clone()),
            _ => None,
        })
        .collect()
}

fn ended(events: &[Event]) -> Vec<(TaskId, EndReason, i64)> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::TaskEnded {
                id,
                reason,
                key: k,
                session,
            } => {
                assert_eq!((*k, session.as_str()), (Some(key()), "s"));
                Some((id.clone(), *reason, event.at))
            }
            _ => None,
        })
        .collect()
}

fn harness(id: &str) -> TaskId {
    TaskId::Harness(id.into())
}

#[test]
fn should_emit_task_started_when_a_transcript_tool_result_carries_tool_use_result_background_task_id()
 {
    let events = both(
        "bg",
        json!({"type": "user", "timestamp": T,
        "toolUseResult": {"backgroundTaskId": "b34lyf0m4"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "started"}]}}),
    );
    let tasks = started(&events);
    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(
        (task.id.clone(), task.kind, task.command.clone(), task.role),
        (harness("b34lyf0m4"), TaskKind::Process, None, None)
    );
    assert_eq!(
        (task.key, task.session.as_str(), task.start),
        (Some(key()), "s", AT)
    );
    assert_eq!(events[0].at, AT);
}

#[test]
fn should_emit_task_started_from_the_text_fallback_when_the_result_says_command_running_in_background_with_id()
 {
    let tasks = started(&both(
        "text",
        json!({"type": "user", "timestamp": T,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a",
            "content": [{"type": "text", "text": "Command running in background with ID: bx9. Output is being written to: /x"}]}]}}),
    ));
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, harness("bx9"));
    let timeout = started(&both(
        "timeout",
        json!({"type": "user", "timestamp": T,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "Command did not complete within its 600s timeout and was moved to the background (ID: ba1z6fbb5). Output is being written to: /x"}]}}),
    ));
    assert_eq!(timeout[0].id, harness("ba1z6fbb5"));
}

#[test]
fn should_emit_no_task_started_when_command_output_merely_mentions_a_background_id() {
    let events = both(
        "mention",
        json!({"type": "user", "timestamp": T,
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "log: Command running in background with ID: zzz"}]}}),
    );
    assert!(events.is_empty());
}

#[test]
fn should_emit_task_started_for_a_server_command_when_marks_would_drop_its_task_id() {
    let row = json!({"type": "user", "timestamp": T,
    "toolUseResult": {"backgroundTaskId": "bsrv"},
    "message": {"content": [
        {"type": "tool_use", "id": "toolu_s", "name": "Bash", "input": {"command": "  npm run dev  "}},
        {"type": "tool_result", "tool_use_id": "toolu_s", "content": "started"},
    ]}});
    let tasks = started(&both("server", row));
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].command.as_deref(), Some("npm run dev"));
    let assistant = json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": "toolu_s", "name": "Bash", "input": {"command": "npm run dev"}}]}});
    let path = common::scratch(format!(
        "switchboard-transcript-tasks-server-use-{}.jsonl",
        std::process::id()
    ));
    std::fs::write(&path, format!("{assistant}\n")).unwrap();
    let mut details = Vec::new();
    lines(&path, 0, |value| details.extend(call_details(&value)));
    assert!(details.is_empty());
}

#[test]
fn should_take_the_command_from_the_preceding_assistant_tool_use_when_the_result_line_has_none() {
    let assistant = json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": "toolu_b", "name": "Bash", "input": {"command": " cargo build --release ", "run_in_background": true}}]}});
    let result = json!({"type": "user", "timestamp": T,
        "toolUseResult": {"backgroundTaskId": "bbuild"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_b", "content": "Command running in background with ID: bbuild"}]}});
    let sleeper = json!({"type": "assistant", "timestamp": T, "message": {"stop_reason": "tool_use", "content": [
        {"type": "tool_use", "id": "toolu_t", "name": "Bash", "input": {"command": "sleep 300"}}]}});
    let timer = json!({"type": "user", "timestamp": T,
        "toolUseResult": {"backgroundTaskId": "bsleep"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_t", "content": "x"}]}});
    let tasks = started(&slimmed(
        "two-line",
        &[assistant.clone(), result.clone(), sleeper, timer],
    ));
    let found: Vec<_> = tasks
        .iter()
        .map(|task| (task.id.clone(), task.command.as_deref()))
        .collect();
    assert_eq!(
        found,
        vec![
            (
                TaskId::Harness("bbuild".into()),
                Some("cargo build --release")
            ),
            (TaskId::Harness("bsleep".into()), Some("sleep 300"))
        ]
    );
    let mut calls = HashMap::new();
    assert!(task_events(&assistant, key(), "s", NOW, &mut calls).is_empty());
    let direct = started(&task_events(&result, key(), "s", NOW, &mut calls));
    assert_eq!(direct[0].command.as_deref(), Some("cargo build --release"));
    assert!(calls.is_empty());
}

#[test]
fn should_keep_a_timer_command_when_the_tool_use_is_in_the_same_value() {
    let tasks = started(&both(
        "timer",
        json!({"type": "user", "timestamp": T,
        "toolUseResult": {"backgroundTaskId": "bt"},
        "message": {"content": [
            {"type": "tool_use", "id": "toolu_t", "name": "Bash", "input": {"command": "sleep 300"}},
            {"type": "tool_result", "tool_use_id": "toolu_t", "content": "x"},
        ]}}),
    ));
    assert_eq!(
        (tasks[0].kind, tasks[0].command.as_deref()),
        (TaskKind::Process, Some("sleep 300"))
    );
}

#[test]
fn should_emit_an_agent_task_started_when_tool_use_result_is_an_async_agent_or_launched_task() {
    let agent = started(&both(
        "agent",
        json!({"type": "user", "timestamp": T,
        "toolUseResult": {"agentId": "a1", "isAsync": true, "status": "async_launched"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "launched"}]}}),
    ));
    assert_eq!(
        (agent[0].id.clone(), agent[0].kind),
        (harness("a1"), TaskKind::Agent)
    );
    let task = started(&both(
        "task",
        json!({"type": "user", "timestamp": T,
        "toolUseResult": {"taskId": "t1", "status": "async_launched"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "launched"}]}}),
    ));
    assert_eq!(
        (task[0].id.clone(), task[0].kind),
        (harness("t1"), TaskKind::Agent)
    );
    let sync = both(
        "sync",
        json!({"type": "user", "timestamp": T,
        "toolUseResult": {"agentId": "a2", "status": "completed"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "done"}]}}),
    );
    assert!(sync.is_empty());
}

#[test]
fn should_emit_task_ended_by_task_id_when_a_notification_resumes_an_agent_through_send_message() {
    let text = "<task-notification>\n<task-id>a1</task-id>\n<tool-use-id>toolu_send</tool-use-id>\n<status>completed</status>\n<summary>Agent finished</summary>\n</task-notification>";
    let events = both(
        "notify",
        json!({"type": "user", "timestamp": T, "message": {"content": text}}),
    );
    assert_eq!(ended(&events), vec![(harness("a1"), EndReason::Exited, AT)]);
    assert!(started(&events).is_empty());
    let blocks = both(
        "notify-blocks",
        json!({"type": "user", "timestamp": T, "message": {"content": [{"type": "text", "text": text}]}}),
    );
    assert_eq!(ended(&blocks), vec![(harness("a1"), EndReason::Exited, AT)]);
    let queued = both(
        "notify-queued",
        json!({"type": "attachment", "timestamp": T, "attachment": {"type": "queued_command", "prompt": text}}),
    );
    assert_eq!(ended(&queued), vec![(harness("a1"), EndReason::Exited, AT)]);
}

#[test]
fn should_emit_task_ended_when_the_notification_arrives_as_a_queue_operation_enqueue() {
    let content = "<task-notification><task-id>b34lyf0m4</task-id><tool-use-id>toolu_a</tool-use-id><status>completed</status></task-notification>";
    let events = both(
        "enqueue",
        json!({"type": "queue-operation", "operation": "enqueue", "timestamp": T, "content": content}),
    );
    assert_eq!(
        ended(&events),
        vec![(harness("b34lyf0m4"), EndReason::Exited, AT)]
    );
    let dequeue = both(
        "dequeue",
        json!({"type": "queue-operation", "operation": "dequeue", "timestamp": T, "content": content}),
    );
    assert!(dequeue.is_empty());
}

#[test]
fn should_emit_no_task_ended_when_a_notification_has_only_a_tool_use_id() {
    let events = both(
        "only-call",
        json!({"type": "user", "timestamp": T,
        "message": {"content": "<task-notification><tool-use-id>toolu_a</tool-use-id></task-notification>"}}),
    );
    assert!(events.is_empty());
}

#[test]
fn should_emit_nothing_when_the_line_has_no_usable_timestamp() {
    let row = json!({"type": "user", "toolUseResult": {"backgroundTaskId": "b1"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_a", "content": "x"}]}});
    assert!(raw(&row).is_empty());
    let mut future = row.clone();
    future["timestamp"] = json!("2099-01-01T00:00:00Z");
    assert!(raw(&future).is_empty());
}

fn process() -> Process {
    Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

#[test]
fn should_emit_task_started_from_scan_when_a_background_result_line_is_appended_after_the_first_read()
 {
    let dir = common::scratch(format!("switchboard-scan-tasks-{}", std::process::id()));
    let project = dir.join("-tmp-project");
    std::fs::create_dir_all(&project).unwrap();
    let p = process();
    let key = p.process_key();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(p),
    });
    board.apply(Event {
        at: 2,
        kind: EventKind::Hook(Hook {
            key: Some(key.into()),
            session: "session".into(),
            writer: "".into(),
            correlation: None,
            action: Action::RunEnd,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    });
    let old = json!({"type": "user", "timestamp": T, "toolUseResult": {"backgroundTaskId": "bold"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_o", "content": "x"}]}});
    let transcript = project.join("session.jsonl");
    std::fs::write(&transcript, format!("{old}\n")).unwrap();
    let view = LiveView::new(&board, 1, 2);
    let mut scanner = Scanner::default();
    let first = scanner.scan(&dir, &view.targets, NOW);
    assert!(started(&first).is_empty());
    let row = json!({"type": "user", "timestamp": T, "toolUseResult": {"backgroundTaskId": "bnew"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_n", "content": "Command running in background with ID: bnew"}]}});
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&transcript)
            .unwrap();
        file.write_all(format!("{row}\n").as_bytes()).unwrap();
    }
    let events = scanner.scan(&dir, &view.targets, NOW);
    let tasks = started(&events);
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        (tasks[0].id.clone(), tasks[0].kind, tasks[0].start),
        (harness("bnew"), TaskKind::Process, AT)
    );
    assert_eq!(
        (tasks[0].key, tasks[0].session.as_str()),
        (Some(key.into()), "session")
    );
    assert!(events.iter().any(
        |e| matches!(&e.kind, EventKind::Hook(h) if h.correlation.as_deref() == Some("toolu_n"))
    ));
    for event in events {
        board.apply(event);
    }
    let agent = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    assert!(agent.spans.tasks.task(&harness("bnew")).is_some());
}

fn declared_by_hook_and_scan(
    hook_at: i64,
    scan_first: bool,
) -> Vec<switchboard::model::tasks::Task> {
    common::default_config();
    let p = process();
    let key = p.process_key();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: AT - 10_000,
        kind: EventKind::ProcessDetect(p),
    });
    let prompt = json!({"session_id": "session"});
    let tool = json!({"session_id": "session", "tool_name": "Bash", "tool_use_id": "toolu_d",
        "tool_input": {"command": "cargo test"}, "tool_response": {"backgroundTaskId": "bdup"}});
    let row = json!({"type": "user", "timestamp": T, "toolUseResult": {"backgroundTaskId": "bdup"},
        "message": {"content": [{"type": "tool_result", "tool_use_id": "toolu_d", "content": "x"}]}});
    let mut events = switchboard::adapter::hook_events(
        Harness::Claude,
        &prompt,
        "RunStart",
        Some(key),
        AT - 5_000,
    );
    let hook =
        switchboard::adapter::hook_events(Harness::Claude, &tool, "ToolEnd", Some(key), hook_at);
    let scan = task_events(&row, key, "session", NOW, &mut HashMap::new());
    assert_eq!(started(&hook).len(), 1);
    assert_eq!(started(&scan).len(), 1);
    if scan_first {
        events.extend(scan);
        events.extend(hook);
    } else {
        events.extend(hook);
        events.extend(scan);
    }
    for event in events {
        board.apply(event);
    }
    let agent = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    agent.spans.tasks.tasks().to_vec()
}

#[test]
fn should_keep_one_task_with_the_earlier_start_when_the_hook_and_a_later_scan_declare_it() {
    for (hook_at, scan_first) in [(AT + 500, false), (AT - 500, false), (AT + 500, true)] {
        let tasks = declared_by_hook_and_scan(hook_at, scan_first);
        assert_eq!(tasks.len(), 1, "{hook_at} {scan_first}");
        assert_eq!(tasks[0].id, harness("bdup"));
        assert_eq!(tasks[0].start, hook_at.min(AT), "{hook_at} {scan_first}");
        assert_eq!(tasks[0].command.as_deref(), Some("cargo test"));
    }
}
