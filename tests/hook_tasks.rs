mod common;

use serde_json::{Value, json};
use switchboard::{
    hook,
    model::events::{Action, Event, EventKind, TaskDeclared},
    model::tasks::{TaskId, TaskKind},
    process::ProcessKey,
};

fn key() -> ProcessKey {
    ProcessKey {
        pid: 42,
        starttime: 7,
        boot: 1,
    }
}

fn parse_all(payload: &Value, event: &str) -> Vec<Event> {
    common::default_config();
    let events = switchboard::adapter::hook_events(
        switchboard::Harness::Claude,
        payload,
        event,
        Some(key()),
        1000,
    );
    for event in &events {
        let bytes = switchboard::wire::encode(event).unwrap();
        assert_eq!(
            format!("{event:?}"),
            format!("{:?}", switchboard::wire::decode(&bytes).unwrap())
        );
    }
    events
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

fn snapshots(events: &[Event]) -> Vec<Vec<TaskDeclared>> {
    events
        .iter()
        .filter_map(|event| match &event.kind {
            EventKind::TaskSnapshot { tasks, .. } => Some(tasks.clone()),
            _ => None,
        })
        .collect()
}

fn post(tool: &str, input: Value, response: Value) -> Vec<Event> {
    parse_all(
        &json!({"session_id":"s", "tool_name":tool, "tool_use_id":"call", "tool_input":input, "tool_response":response}),
        "PostToolUse",
    )
}

#[test]
fn should_emit_task_started_with_id_and_normalized_command_when_post_tool_use_tool_response_carries_background_task_id()
 {
    let events = post(
        "Bash",
        json!({"command":"  TOKEN=abc123 cargo test  ", "run_in_background":true}),
        json!({"stdout":"", "backgroundTaskId":"bg1"}),
    );
    assert!(matches!(&events[0].kind, EventKind::Hook(h) if h.action == Action::AttentionClear));
    let tasks = started(&events);
    assert_eq!(tasks.len(), 1);
    let task = &tasks[0];
    assert_eq!(task.id, TaskId::Harness("bg1".into()));
    assert_eq!(task.kind, TaskKind::Process);
    assert_eq!(
        task.command.as_deref(),
        Some(switchboard::transcript::task_command("TOKEN=abc123 cargo test").as_str())
    );
    assert!(!task.command.as_deref().unwrap().contains("abc123"));
    assert_eq!(task.role, None);
    assert_eq!(task.key, Some(key().into()));
    assert_eq!((task.session.as_str(), task.start), ("s", 1000));
}

#[test]
fn should_emit_an_agent_task_started_when_tool_response_has_agent_id_with_status_async_launched() {
    let tasks = started(&post(
        "Agent",
        json!({"prompt":"x"}),
        json!({"status":"async_launched", "agentId":"a1"}),
    ));
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        (tasks[0].id.clone(), tasks[0].kind, tasks[0].command.clone()),
        (TaskId::Harness("a1".into()), TaskKind::Agent, None)
    );
}

#[test]
fn should_emit_no_task_started_when_an_agent_id_finished_synchronously() {
    assert!(
        started(&post(
            "Agent",
            json!({}),
            json!({"status":"completed", "agentId":"a1"})
        ))
        .is_empty()
    );
}

#[test]
fn should_emit_an_agent_task_started_when_tool_response_is_a_local_workflow_task_id() {
    let tasks = started(&post(
        "Workflow",
        json!({}),
        json!({"taskId":"wf1", "taskType":"local_workflow"}),
    ));
    assert_eq!(tasks.len(), 1);
    assert_eq!(
        (tasks[0].id.clone(), tasks[0].kind),
        (TaskId::Harness("wf1".into()), TaskKind::Agent)
    );
    let tasks = started(&post(
        "Task",
        json!({}),
        json!({"taskId":"t1", "status":"async_launched"}),
    ));
    assert_eq!(tasks[0].kind, TaskKind::Agent);
}

#[test]
fn should_declare_no_role_when_the_backgrounded_tool_is_monitor() {
    let tasks = started(&post(
        "Monitor",
        json!({"command":"tail -f log"}),
        json!({"backgroundTaskId":"m1"}),
    ));
    assert_eq!(tasks[0].role, None);
    assert_eq!(tasks[0].kind, TaskKind::Process);
}

#[test]
fn should_emit_no_task_started_when_tool_response_has_no_task_id() {
    for response in [
        json!({"stdout":"ok"}),
        json!("text"),
        json!(null),
        json!({"backgroundTaskId":"bad id/.."}),
        json!({"backgroundTaskId":7}),
    ] {
        assert!(
            started(&post("Bash", json!({"command":"ls"}), response.clone())).is_empty(),
            "{response}"
        );
    }
    assert!(
        started(&parse_all(
            &json!({"session_id":"s", "tool_name":"Bash"}),
            "PostToolUse"
        ))
        .is_empty()
    );
}

#[test]
fn should_emit_no_task_started_when_the_event_is_not_post_tool_use() {
    let payload = json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c", "tool_response":{"backgroundTaskId":"bg1"}});
    for event in ["PreToolUse", "PostToolUseFailure", "Stop"] {
        assert!(started(&parse_all(&payload, event)).is_empty(), "{event}");
    }
}

#[test]
fn should_emit_task_started_on_tool_end_but_not_on_the_attention_clear_older_installs_send() {
    let payload = json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c", "tool_response":{"backgroundTaskId":"bg1"}});
    assert_eq!(started(&parse_all(&payload, "ToolEnd")).len(), 1);
    assert_eq!(started(&parse_all(&payload, "PostToolUse")).len(), 1);
    assert!(started(&parse_all(&payload, "AttentionClear")).is_empty());
}

#[test]
fn should_emit_no_task_events_when_the_session_is_missing() {
    let payload = json!({"tool_name":"Bash", "tool_response":{"backgroundTaskId":"bg1"}, "background_tasks":[]});
    assert!(parse_all(&payload, "PostToolUse").is_empty());
    assert!(parse_all(&payload, "Stop").is_empty());
}

fn stop(tasks: Value) -> Vec<Event> {
    parse_all(&json!({"session_id":"s", "background_tasks":tasks}), "Stop")
}

#[test]
fn should_emit_a_task_snapshot_of_only_running_and_pending_entries_when_stop_carries_background_tasks()
 {
    let events = stop(json!([
        {"id":"b1", "type":"shell", "status":"running", "command":" sleep 30 "},
        {"id":"b2", "type":"shell", "status":"completed", "command":"ls"},
        {"id":"a1", "type":"subagent", "status":"pending", "command":"PRIVATE"},
        {"id":"w1", "type":"workflow"},
        {"id":"t1", "type":"teammate", "status":"running"},
        {"id":"c1", "type":"cloud session", "status":"running"},
        {"id":"m1", "type":"monitor", "status":"running", "server":"ci", "tool":"watch_run"},
        {"id":"p1", "type":"MCP task", "status":"running"},
        {"id":"f1", "type":"shell", "status":"failed"},
        {"id":"u1", "type":"mystery", "status":"running"},
        {"id":"bad id", "type":"shell", "status":"running"},
        "b9",
    ]));
    let snapshots = snapshots(&events);
    assert_eq!(snapshots.len(), 1);
    let listed: Vec<_> = snapshots[0]
        .iter()
        .map(|t| (t.id.clone(), t.kind, t.command.clone(), t.role))
        .collect();
    let harness = |id: &str| TaskId::Harness(id.into());
    assert_eq!(
        listed,
        vec![
            (
                harness("b1"),
                TaskKind::Process,
                Some("sleep 30".into()),
                None
            ),
            (harness("a1"), TaskKind::Agent, None, None),
            (harness("w1"), TaskKind::Agent, None, None),
            (harness("t1"), TaskKind::Agent, None, None),
            (harness("c1"), TaskKind::Agent, None, None),
            (harness("m1"), TaskKind::Process, None, None),
            (harness("p1"), TaskKind::External, None, None),
        ]
    );
    assert!(
        snapshots[0]
            .iter()
            .all(|t| t.session == "s" && t.key == Some(key().into()) && t.start == 1000)
    );
}

#[test]
fn should_not_emit_a_task_snapshot_when_the_run_end_comes_from_a_subagent() {
    let payload = json!({
        "session_id": "s",
        "agent_id": "agent-1",
        "background_tasks": [{"id":"b1", "type":"shell", "status":"running", "command":"sleep 30"}],
    });
    assert!(snapshots(&parse_all(&payload, "RunEnd")).is_empty());
    assert!(snapshots(&parse_all(&payload, "Stop")).is_empty());
}

#[test]
fn should_cap_the_task_snapshot_when_stop_lists_more_tasks_than_the_wire_allows() {
    let tasks: Vec<Value> = (0..200)
        .map(|i| json!({"id":format!("b{i}"), "type":"shell", "status":"running"}))
        .collect();
    let snapshots = snapshots(&stop(Value::Array(tasks)));
    assert_eq!(snapshots[0].len(), switchboard::wire::SNAPSHOT_CAP);
}

#[test]
fn should_emit_an_empty_task_snapshot_when_stop_carries_an_empty_background_tasks_array() {
    assert_eq!(snapshots(&stop(json!([]))), vec![Vec::new()]);
}

#[test]
fn should_emit_no_task_snapshot_when_stop_has_no_background_tasks_field() {
    let events = parse_all(&json!({"session_id":"s"}), "Stop");
    assert_eq!(events.len(), 1);
    assert!(snapshots(&events).is_empty());
    assert!(snapshots(&stop(json!({"id":"b1", "type":"shell"}))).is_empty());
    assert!(snapshots(&stop(json!("shell"))).is_empty());
}

#[test]
fn should_emit_no_task_snapshot_when_the_event_is_not_a_run_end() {
    let payload = json!({"session_id":"s", "background_tasks":[{"id":"b1", "type":"shell", "status":"running"}]});
    for event in [
        "UserPromptSubmit",
        "SubagentStop",
        "PermissionRequest",
        "PostToolUse",
    ] {
        assert!(snapshots(&parse_all(&payload, event)).is_empty(), "{event}");
    }
}

#[test]
fn should_emit_the_hook_first_when_a_task_snapshot_is_also_emitted() {
    let tasks = json!([{"id":"b1", "type":"shell", "status":"running", "command":"cargo test"}]);
    let events = stop(tasks.clone());
    assert_eq!(events.len(), 2);
    let alone = hook::parse(
        &json!({"session_id":"s", "background_tasks":tasks}),
        "RunEnd",
        Some(key()),
        1000,
    )
    .unwrap();
    assert_eq!(format!("{:?}", events[0]), format!("{alone:?}"));
    assert!(matches!(events[0].kind, EventKind::Hook(_)));
    assert!(matches!(events[1].kind, EventKind::TaskSnapshot { .. }));
}
