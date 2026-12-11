mod common;

use std::path::{Path, PathBuf};
use switchboard::{
    backfill::{BackfillRequest, emit, full_needed, pause_after},
    model::events::{ChildObservation, Event, EventKind, Usage},
    model::spans::Spans,
    process::ProcessKey,
};

const KEY: ProcessKey = ProcessKey {
    pid: 42,
    starttime: 7,
    boot: 1,
};

fn row(id: &str, time: &str) -> String {
    format!(
        "{{\"type\":\"assistant\",\"timestamp\":\"{time}\",\"message\":{{\"id\":\"{id}\",\"model\":\"test\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":2}},\"stop_reason\":\"end_turn\"}}}}\n"
    )
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

struct Tree {
    root: PathBuf,
    session: PathBuf,
}

impl Tree {
    fn new(tag: &str) -> Self {
        let root = common::scratch(format!("switchboard-backfill-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let session = root.join("-tmp-project/session");
        write(
            &root.join("-tmp-project/session.jsonl"),
            &row("r1", "2026-11-05T12:00:00Z"),
        );
        let subagents = session.join("subagents");
        write(
            &subagents.join("agent-a.meta.json"),
            "{\"agentType\":\"Explore\"}",
        );
        write(
            &subagents.join("agent-a.jsonl"),
            &(row("a1", "2026-11-05T12:00:00Z") + &row("a2", "2026-11-05T12:00:30Z")),
        );
        for (run, agent) in [("wf_1", "b"), ("wf_2", "c")] {
            let dir = subagents.join("workflows").join(run);
            write(
                &dir.join(format!("agent-{agent}.meta.json")),
                "{\"agentType\":\"worker\"}",
            );
            write(
                &dir.join(format!("agent-{agent}.jsonl")),
                &row(&format!("{agent}1"), "2026-11-05T12:01:00Z"),
            );
        }
        Self { root, session }
    }

    fn request(&self, run: Option<&str>) -> BackfillRequest {
        BackfillRequest {
            harness: switchboard::Harness::Claude,
            key: KEY,
            session: "session".into(),
            dir: self.session.clone(),
            run: run.map(|r| self.session.join("subagents/workflows").join(r)),
        }
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn collect(request: &BackfillRequest) -> Vec<Event> {
    let mut events = Vec::new();
    emit(request, &mut |e| events.push(e));
    events
}

fn messages(events: &[Event]) -> Vec<String> {
    let mut out: Vec<String> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Usage(Usage { message, .. }) => Some(message.clone()),
            _ => None,
        })
        .collect();
    out.sort();
    out
}

fn children(events: &[Event]) -> Vec<ChildObservation> {
    let mut out: Vec<ChildObservation> = events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::ChildObserved(c) => Some(c.clone()),
            EventKind::WorkerObserved { child, .. } => Some(child.clone()),
            _ => None,
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[test]
fn should_emit_keyed_usage_for_root_flat_and_workflow_agents_when_backfilling_a_session_dir() {
    let tree = Tree::new("whole");
    let events = collect(&tree.request(None));
    assert_eq!(messages(&events), ["a:a1", "a:a2", "b:b1", "c:c1", "r1"]);
    for event in &events {
        if let EventKind::Usage(u) = &event.kind {
            assert_eq!(u.key, KEY.into());
            assert_eq!(u.session, "session");
        }
    }
}

#[test]
fn should_emit_only_that_runs_agents_when_a_run_dir_is_given() {
    let tree = Tree::new("run");
    let events = collect(&tree.request(Some("wf_1")));
    assert_eq!(messages(&events), ["b:b1"]);
    assert_eq!(children(&events).len(), 1);
}

#[test]
fn should_emit_every_child_closed_at_its_last_activity_when_backfilling() {
    let tree = Tree::new("closed");
    let found = children(&collect(&tree.request(None)));
    let ids: Vec<_> = found.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids, ["a", "b", "c"]);
    for child in &found {
        assert_eq!(child.end, Some(child.last_activity));
        assert_eq!(child.key, KEY.into());
    }
    assert_eq!(found[0].label, "Explore");
    assert_eq!(found[1].label, "worker");
    assert_eq!(found[0].last_activity - found[0].start, 30_000);
}

#[test]
fn should_skip_unusable_lines_when_backfilling() {
    let tree = Tree::new("junk");
    let transcript = tree.root.join("-tmp-project/session.jsonl");
    let body = format!("not json\n{}{{\"half", row("r2", "2026-11-05T12:00:00Z"));
    write(&transcript, &body);
    let events = collect(&tree.request(Some("wf_2")));
    assert_eq!(messages(&events), ["c:c1"]);
    assert_eq!(
        messages(&collect(&tree.request(None))),
        ["a:a1", "a:a2", "b:b1", "c:c1", "r2"]
    );
}

#[test]
fn should_round_trip_a_request_through_its_arguments() {
    let tree = Tree::new("args");
    for request in [tree.request(None), tree.request(Some("wf_1"))] {
        let args = request.args();
        assert_eq!(args[0], "backfill");
        assert_eq!(BackfillRequest::parse(&args[1..]).unwrap(), request);
    }
}

#[test]
fn should_reject_arguments_when_a_flag_or_the_session_dir_is_missing() {
    let words = |s: &[&str]| s.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    assert!(
        BackfillRequest::parse(&words(&[
            "--harness",
            "claude",
            "--pid",
            "1",
            "--start",
            "1",
            "--boot",
            "1",
            "--session",
            "s"
        ]))
        .is_err()
    );
    assert!(
        BackfillRequest::parse(&words(&[
            "--harness",
            "claude",
            "--pid",
            "1",
            "--start",
            "1",
            "--session",
            "s",
            "/d"
        ]))
        .is_err()
    );
    assert!(
        BackfillRequest::parse(&words(&[
            "--harness",
            "claude",
            "--pid",
            "x",
            "--start",
            "1",
            "--boot",
            "1",
            "--session",
            "s",
            "/d"
        ]))
        .is_err()
    );
    assert!(
        BackfillRequest::parse(&words(&[
            "--harness",
            "claude",
            "--pid",
            "1",
            "--start",
            "1",
            "--boot",
            "1",
            "--session",
            "s",
            "/a",
            "/b",
            "/c"
        ]))
        .is_err()
    );
}

#[cfg_attr(
    windows,
    ignore = "WINDOWS-TODO(W2): ipc::datagram_pair is unsupported"
)]
#[tokio::test]
async fn should_accept_a_child_observed_datagram_and_reject_other_kinds_in_the_collector() {
    let (client, server) = switchboard::ipc::datagram_pair().unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    tokio::spawn(switchboard::collector::run(
        server,
        tx,
        tokio::sync::mpsc::channel(16).0,
    ));
    let tick = Event::now(EventKind::Tick);
    let death = Event::now(EventKind::ProcessDeath(KEY));
    let child = Event::now(EventKind::ChildObserved(ChildObservation {
        key: KEY.into(),
        session: "session".into(),
        id: "a".into(),
        label: "x".into(),
        start: 1,
        last_activity: 2,
        end: Some(2),
        blocking: false,
        in_flight: false,
        kind: switchboard::model::events::ChildKind::Plain,
    }));
    for event in [&tick, &death, &child] {
        client
            .send(&switchboard::wire::encode(event).unwrap())
            .await
            .unwrap();
    }
    let got = rx.recv().await.unwrap();
    assert!(matches!(got.kind, EventKind::ChildObserved(c) if c.id == "a"));
    assert!(rx.try_recv().is_err());
}

#[test]
fn should_pause_after_every_batch_of_sends() {
    assert_eq!(pause_after(0), None);
    let pauses: Vec<u64> = (1..=200).filter(|n| pause_after(*n).is_some()).collect();
    assert_eq!(pauses, [64, 128, 192]);
}

#[test]
fn should_need_a_full_backfill_unless_the_marker_is_at_or_after_both_mtimes() {
    assert!(full_needed(None, Some(1), Some(1)));
    assert!(!full_needed(Some(10), Some(10), Some(5)));
    assert!(full_needed(Some(10), Some(11), Some(5)));
    assert!(full_needed(Some(10), Some(5), Some(11)));
    assert!(!full_needed(Some(10), None, None));
}

fn observed(id: &str, start: i64, last: i64, end: Option<i64>) -> ChildObservation {
    ChildObservation {
        key: KEY.into(),
        session: "session".into(),
        id: id.into(),
        label: "x".into(),
        start,
        last_activity: last,
        end,
        blocking: false,
        in_flight: false,
        kind: switchboard::model::events::ChildKind::Plain,
    }
}

#[test]
fn should_prune_a_child_from_the_working_set_once_its_span_has_been_closed_past_the_window() {
    let mut spans = Spans::default();
    spans.observe(observed("done", 10, 20, Some(20)));
    spans.observe(observed("live", 10, 100_000, None));
    spans.expire(100_000);
    assert!(spans.children.contains_key("done"));
    spans.expire(120_020);
    assert!(!spans.children.contains_key("done"));
    assert!(spans.children.contains_key("live"));
    let span = spans.activity.iter().find(|s| s.writer == "done").unwrap();
    assert_eq!((span.start, span.end), (10, Some(20)));
}

#[test]
fn should_keep_a_child_in_the_working_set_while_it_has_an_open_attention_span() {
    let mut spans = Spans::default();
    spans.observe(observed("asking", 10, 20, Some(20)));
    let raise = switchboard::model::events::Hook {
        key: Some(KEY.into()),
        session: "session".into(),
        writer: "asking".into(),
        correlation: Some("call".into()),
        action: switchboard::model::events::Action::AttentionRaise,
        user_input: false,
        label: None,
        tool: None,
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    };
    assert!(spans.apply(&raise, 30));
    spans.expire(1_000_000);
    assert!(spans.children.contains_key("asking"));
}

#[test]
fn should_ignore_a_stale_backfill_record_when_a_live_child_has_newer_activity() {
    let mut spans = Spans::default();
    spans.observe(observed("kid", 10, 200, None));
    assert!(!spans.observe(observed("kid", 10, 100, Some(100))));
    assert!(!spans.children["kid"].ended);
    assert_eq!(spans.children["kid"].last_activity, 200);
    let span = spans.activity.iter().find(|s| s.writer == "kid").unwrap();
    assert_eq!(span.end, None);
}

fn typed(kind: &str, time: &str, body: &str) -> String {
    format!("{{\"type\":\"{kind}\",\"timestamp\":\"{time}\",\"message\":{body}}}\n")
}

#[test]
fn should_emit_one_closed_child_per_burst_when_a_subagent_was_resumed_hours_later() {
    let tree = Tree::new("bursts");
    let body = typed("user", "2026-11-05T12:00:00Z", "{\"content\":\"go\"}")
        + &typed(
            "assistant",
            "2026-11-05T12:05:00Z",
            "{\"stop_reason\":\"end_turn\",\"content\":[]}",
        )
        + &typed("user", "2026-11-05T15:00:00Z", "{\"content\":\"again\"}")
        + &typed(
            "assistant",
            "2026-11-05T15:04:00Z",
            "{\"stop_reason\":\"end_turn\",\"content\":[]}",
        );
    write(&tree.session.join("subagents/agent-a.jsonl"), &body);
    let found: Vec<_> = children(&collect(&tree.request(None)))
        .into_iter()
        .filter(|c| c.id == "a")
        .map(|c| (c.end.unwrap() - c.start) / 60_000)
        .collect();
    assert_eq!(found, [5, 4]);
}

#[test]
fn should_emit_a_root_tool_wait_when_backfilling_a_long_bash_call() {
    let tree = Tree::new("root-wait");
    let body = typed("user", "2026-11-05T12:00:00Z", "{\"content\":\"go\"}")
        + &typed(
            "assistant",
            "2026-11-05T12:01:00Z",
            "{\"stop_reason\":\"tool_use\",\"content\":[{\"type\":\"tool_use\",\"id\":\"toolu_a\",\"name\":\"Bash\",\"input\":{}}]}",
        )
        + &typed(
            "user",
            "2026-11-05T12:09:00Z",
            "{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"toolu_a\",\"content\":\"ok\"}]}",
        )
        + &typed(
            "assistant",
            "2026-11-05T12:10:00Z",
            "{\"stop_reason\":\"end_turn\",\"content\":[]}",
        );
    write(&tree.root.join("-tmp-project/session.jsonl"), &body);
    let waits: Vec<_> = collect(&tree.request(None))
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::ToolWaitObserved(w) => Some((w.writer, (w.end.unwrap() - w.start) / 60_000)),
            _ => None,
        })
        .collect();
    assert_eq!(waits, [(String::new(), 8)]);
}

fn bash_rows(id: &str, command: &str) -> String {
    format!(
        "{{\"type\":\"user\",\"timestamp\":\"2026-11-05T12:00:00Z\",\"message\":{{\"content\":\"go\"}}}}\n\
         {{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T12:01:00Z\",\"message\":{{\"stop_reason\":\"tool_use\",\"content\":[{{\"type\":\"tool_use\",\"id\":\"{id}\",\"name\":\"Bash\",\"input\":{{\"command\":\"{command}\"}}}}]}}}}\n\
         {{\"type\":\"user\",\"timestamp\":\"2026-11-05T12:05:00Z\",\"message\":{{\"content\":[{{\"type\":\"tool_result\",\"tool_use_id\":\"{id}\",\"content\":\"ok\"}}]}}}}\n\
         {{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T12:06:00Z\",\"message\":{{\"stop_reason\":\"end_turn\",\"content\":[]}}}}\n"
    )
}

#[test]
fn should_emit_closed_tool_calls_for_root_and_flat_subagents_but_not_workflow_workers_when_backfilling()
 {
    let tree = Tree::new("calls");
    write(
        &tree.root.join("-tmp-project/session.jsonl"),
        &bash_rows("toolu_r", "cargo test"),
    );
    write(
        &tree.session.join("subagents/agent-a.jsonl"),
        &bash_rows("toolu_a", "npm run build"),
    );
    write(
        &tree.session.join("subagents/workflows/wf_1/agent-b.jsonl"),
        &bash_rows("toolu_b", "make"),
    );
    let mut calls: Vec<_> = collect(&tree.request(None))
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::ToolCallObserved(call) => Some((call.writer, call.id, call.category)),
            _ => None,
        })
        .collect();
    calls.sort();
    assert_eq!(
        calls,
        vec![
            (
                "".to_string(),
                "toolu_r".to_string(),
                "cargo test".to_string()
            ),
            (
                "a".to_string(),
                "toolu_a".to_string(),
                "npm run".to_string()
            ),
        ]
    );
}

#[test]
fn should_reject_arguments_when_the_harness_is_missing_or_unknown() {
    let words = |s: &[&str]| s.iter().map(|w| w.to_string()).collect::<Vec<_>>();
    let rest = [
        "--pid",
        "1",
        "--start",
        "1",
        "--boot",
        "1",
        "--session",
        "s",
        "/d",
    ];
    assert!(BackfillRequest::parse(&words(&rest)).is_err());
    let unknown: Vec<_> = ["--harness", "aider"].into_iter().chain(rest).collect();
    assert!(BackfillRequest::parse(&words(&unknown)).is_err());
    let known: Vec<_> = ["--harness", "pi"].into_iter().chain(rest).collect();
    assert_eq!(
        BackfillRequest::parse(&words(&known)).unwrap().harness,
        switchboard::Harness::Pi
    );
}

#[test]
fn should_emit_nothing_when_the_harness_has_no_backfill() {
    let tree = Tree::new("codex");
    let mut found = Vec::new();
    let request = BackfillRequest {
        harness: switchboard::Harness::Codex,
        ..tree.request(None)
    };
    emit(&request, &mut |event| found.push(event));
    assert!(found.is_empty());
    let mut claude = Vec::new();
    emit(&tree.request(None), &mut |event| claude.push(event));
    assert!(!claude.is_empty());
}
