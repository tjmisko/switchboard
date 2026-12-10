mod common;

use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, Event, EventKind, Hook},
    model::live::LiveView,
    scan::Scanner,
};

#[test]
fn claude_artifacts_supply_children_and_keyed_usage() {
    let dir = common::scratch(format!("switchboard-scan-{}", std::process::id()));
    let project = dir.join("-tmp-project");
    let children = project.join("session/subagents");
    std::fs::create_dir_all(&children).unwrap();
    let p = Process {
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
    let row = "{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T12:00:00Z\",\"message\":{\"id\":\"m1\",\"model\":\"test\",\"usage\":{\"input_tokens\":10,\"output_tokens\":2},\"stop_reason\":null}}\n";
    std::fs::write(project.join("session.jsonl"), row).unwrap();
    std::fs::write(
        children.join("agent-child.meta.json"),
        "{\"agentType\":\"Explore\"}",
    )
    .unwrap();
    std::fs::write(children.join("agent-child.jsonl"), row).unwrap();
    let view = LiveView::new(&board, 1, 2);
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&dir, &view.targets, 50).is_empty());
    for path in [
        project.join("session.jsonl"),
        children.join("agent-child.jsonl"),
    ] {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(row.as_bytes()).unwrap();
    }
    let events = scanner.scan(&dir, &view.targets, 100);
    assert_eq!(events.len(), 3);
    let mut reports = Vec::new();
    for event in events {
        let bytes = switchboard::wire::encode(&event).unwrap();
        assert_eq!(
            format!("{event:?}"),
            format!("{:?}", switchboard::wire::decode(&bytes).unwrap())
        );
        if let EventKind::Usage(u) = &event.kind {
            reports.push((event.at, u.clone()));
        }
        board.apply(event);
    }
    assert_eq!(reports.len(), 2);
    assert_eq!(reports.iter().map(|(_, u)| u.tokens[0]).sum::<u64>(), 20);
    assert_eq!(
        board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
    assert!(scanner.scan(&dir, &view.targets, 200).is_empty());
    let last = board.agents().next().unwrap().spans.children["child"].last_activity;
    board.apply(Event {
        at: last + 120_000,
        kind: EventKind::Tick,
    });
    assert_eq!(
        board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
    board.apply(Event {
        at: last + 30 * 60_000,
        kind: EventKind::Tick,
    });
    assert_eq!(board.agents().next().unwrap().spans.status(), Status::Idle);
    for path in [
        project.join("session.jsonl"),
        children.join("agent-child.meta.json"),
        children.join("agent-child.jsonl"),
    ] {
        std::fs::remove_file(path).unwrap();
    }
    for path in [children, project.join("session"), project, dir] {
        std::fs::remove_dir(path).unwrap();
    }
}

fn named_board(tag: &str) -> (std::path::PathBuf, Switchboard) {
    named_board_for(tag, Harness::Claude)
}

fn named_board_for(tag: &str, harness: Harness) -> (std::path::PathBuf, Switchboard) {
    let dir = common::scratch(format!("switchboard-names-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 7,
        boot: 1,
        parent: None,
    };
    let key = p.process_key();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(p),
    });
    if harness == Harness::Codex {
        board.apply(Event {
            at: 2,
            kind: EventKind::SessionStart {
                key: key.into(),
                session: "session".into(),
            },
        });
    }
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
    (dir, board)
}

fn title_after(tag: &str, record: Option<&str>) -> String {
    let (dir, mut board) = named_board(tag);
    if let Some(record) = record {
        std::fs::write(dir.join("42.json"), record).unwrap();
    }
    let view = LiveView::new(&board, 1, 2);
    for event in Scanner::default().names(&dir, &view.targets, 100) {
        board.apply(event);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    board.agents().next().unwrap().title.clone()
}

#[test]
fn should_title_session_from_claude_session_file_when_pid_start_and_session_match() {
    let record =
        r#"{"pid":42,"procStart":"7","sessionId":"session","name":"  switchboard-fix-focus  "}"#;
    assert_eq!(title_after("match", Some(record)), "switchboard-fix-focus");
}

#[test]
fn should_keep_default_title_when_process_start_differs() {
    let record = r#"{"pid":42,"procStart":"8","sessionId":"session","name":"stale"}"#;
    assert_eq!(title_after("stale", Some(record)), "claude");
}

#[test]
fn should_keep_default_title_when_session_id_differs() {
    let record = r#"{"pid":42,"procStart":"7","sessionId":"other","name":"other"}"#;
    assert_eq!(title_after("other", Some(record)), "claude");
}

#[test]
fn should_keep_default_title_when_file_is_missing_malformed_or_unnamed() {
    assert_eq!(title_after("missing", None), "claude");
    assert_eq!(title_after("malformed", Some("{\"pid\":42,")), "claude");
    assert_eq!(
        title_after(
            "blank",
            Some(r#"{"pid":42,"procStart":"7","sessionId":"session","name":"   "}"#)
        ),
        "claude"
    );
    assert_eq!(
        title_after(
            "number",
            Some(r#"{"pid":42,"procStart":"7","sessionId":"session","name":5}"#)
        ),
        "claude"
    );
}

#[test]
fn should_cap_title_length_when_name_is_oversized() {
    let record = format!(
        r#"{{"pid":42,"procStart":"7","sessionId":"session","name":"{}"}}"#,
        "é".repeat(300)
    );
    assert_eq!(title_after("long", Some(&record)).chars().count(), 128);
}

#[test]
fn should_report_no_change_when_name_is_unchanged() {
    let (dir, mut board) = named_board("same");
    std::fs::write(
        dir.join("42.json"),
        r#"{"pid":42,"procStart":"7","sessionId":"session","name":"n"}"#,
    )
    .unwrap();
    let view = LiveView::new(&board, 1, 2);
    let scanner = Scanner::default();
    let first: Vec<bool> = scanner
        .names(&dir, &view.targets, 100)
        .into_iter()
        .map(|e| board.apply(e))
        .collect();
    let second: Vec<bool> = scanner
        .names(&dir, &view.targets, 200)
        .into_iter()
        .map(|e| board.apply(e))
        .collect();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!((first, second), (vec![true], vec![false]));
}

#[test]
fn should_not_log_name_events() {
    let event = Event {
        at: 1,
        kind: EventKind::Named {
            key: switchboard::process::ProcessKey {
                boot: 1,
                pid: 42,
                starttime: 7,
            }
            .into(),
            name: "n".into(),
        },
    };
    assert!(switchboard::wire::encode(&event).is_err());
}

fn codex_title_after(tag: &str, index: Option<&str>) -> String {
    let (dir, mut board) = named_board_for(tag, Harness::Codex);
    let path = dir.join("session_index.jsonl");
    if let Some(index) = index {
        std::fs::write(&path, index).unwrap();
    }
    let view = LiveView::new(&board, 1, 2);
    for event in Scanner::default().codex_names(&path, &view.targets, 100) {
        board.apply(event);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    board.agents().next().unwrap().title.clone()
}

#[test]
fn should_title_codex_session_from_thread_name_when_id_matches() {
    let index = "{\"id\":\"other\",\"thread_name\":\"Not this\"}\n{\"id\":\"session\",\"thread_name\":\" Digest downloads \"}\n";
    assert_eq!(
        codex_title_after("codex-match", Some(index)),
        "Digest downloads"
    );
}

#[test]
fn should_use_latest_thread_name_when_codex_session_was_renamed() {
    let index = "{\"id\":\"session\",\"thread_name\":\"First\"}\n{\"id\":\"session\",\"thread_name\":\"Second\"}\n";
    assert_eq!(codex_title_after("codex-renamed", Some(index)), "Second");
}

#[test]
fn should_skip_malformed_and_partial_lines_when_reading_codex_index() {
    let index =
        "not json\n{\"id\":\"session\",\"thread_name\":\"Good\"}\n{\"id\":\"session\",\"thread_na";
    assert_eq!(codex_title_after("codex-malformed", Some(index)), "Good");
}

#[test]
fn should_keep_default_codex_title_when_index_is_missing_unmatched_or_blank() {
    assert_eq!(codex_title_after("codex-missing", None), "codex");
    assert_eq!(
        codex_title_after(
            "codex-unmatched",
            Some("{\"id\":\"other\",\"thread_name\":\"x\"}\n")
        ),
        "codex"
    );
    assert_eq!(
        codex_title_after(
            "codex-blank",
            Some("{\"id\":\"session\",\"thread_name\":\"  \"}\n")
        ),
        "codex"
    );
}

#[test]
fn should_title_pi_session_when_hook_carries_session_name() {
    let (dir, mut board) = named_board_for("pi", Harness::Pi);
    let key = board
        .agents()
        .next()
        .unwrap()
        .process()
        .unwrap()
        .process_key();
    for (name, expected) in [("fix tests", "fix tests"), ("renamed", "renamed")] {
        let payload = serde_json::json!({"session_id": "session", "session_name": name});
        let event = switchboard::hook::parse(&payload, "SessionStart", Some(key), 10).unwrap();
        board.apply(event);
        assert_eq!(board.agents().next().unwrap().title, expected);
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

fn claude_title(tag: &str, record: Option<&str>, transcript: Option<&str>) -> String {
    let (dir, mut board) = named_board(tag);
    if let Some(record) = record {
        std::fs::write(dir.join("42.json"), record).unwrap();
    }
    if let Some(transcript) = transcript {
        std::fs::create_dir_all(dir.join("-tmp-project")).unwrap();
        std::fs::write(dir.join("-tmp-project/session.jsonl"), transcript).unwrap();
    }
    let view = LiveView::new(&board, 1, 2);
    let mut scanner = Scanner::default();
    let mut events = scanner.scan(&dir, &view.targets, 100);
    events.extend(scanner.names(&dir, &view.targets, 100));
    for event in events {
        board.apply(event);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    board.agents().next().unwrap().title.clone()
}

const TITLES: &str = "{\"type\":\"ai-title\",\"aiTitle\":\"First guess\",\"sessionId\":\"session\"}\n{\"type\":\"ai-title\",\"aiTitle\":\" Remote cargo tool \",\"sessionId\":\"session\"}\n";

#[test]
fn should_use_latest_ai_title_when_session_name_is_derived() {
    let record = r#"{"pid":42,"procStart":"7","sessionId":"session","name":"project-5b","nameSource":"derived"}"#;
    assert_eq!(
        claude_title("ai-derived", Some(record), Some(TITLES)),
        "Remote cargo tool"
    );
}

#[test]
fn should_prefer_user_name_over_ai_title_when_session_was_renamed() {
    let record =
        r#"{"pid":42,"procStart":"7","sessionId":"session","name":"my-name","nameSource":"user"}"#;
    assert_eq!(
        claude_title("ai-user", Some(record), Some(TITLES)),
        "my-name"
    );
}

#[test]
fn should_use_ai_title_when_session_file_is_missing() {
    assert_eq!(
        claude_title("ai-nofile", None, Some(TITLES)),
        "Remote cargo tool"
    );
}

#[test]
fn should_ignore_ai_title_when_it_names_another_session() {
    let other = "{\"type\":\"ai-title\",\"aiTitle\":\"Other\",\"sessionId\":\"other\"}\n";
    assert_eq!(claude_title("ai-other", None, Some(other)), "claude");
}

#[test]
fn should_keep_default_title_when_name_is_derived_and_no_ai_title_exists() {
    let record = r#"{"pid":42,"procStart":"7","sessionId":"session","name":"project-5b","nameSource":"derived"}"#;
    let blank = "{\"type\":\"ai-title\",\"aiTitle\":\"   \",\"sessionId\":\"session\"}\n{\"type\":\"ai-title\",\"aiTitle\":5,\"sessionId\":\"session\"}\n";
    assert_eq!(claude_title("ai-none", Some(record), None), "claude");
    assert_eq!(
        claude_title("ai-blank", Some(record), Some(blank)),
        "claude"
    );
}

fn row(id: &str, time: &str) -> String {
    format!(
        "{{\"timestamp\":\"{time}\",\"message\":{{\"id\":\"{id}\",\"model\":\"test\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":2}},\"stop_reason\":null}}}}\n"
    )
}

fn append(path: &std::path::Path, text: &str) {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

fn usage_ids(events: &[Event]) -> Vec<String> {
    events
        .iter()
        .filter_map(|e| match &e.kind {
            EventKind::Usage(u) => Some(u.message.clone()),
            _ => None,
        })
        .collect()
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

#[test]
fn should_read_only_the_appended_lines_when_a_tracked_transcript_grows() {
    let (dir, board) = named_board("cursor-grow");
    let transcript = dir.join("-tmp-project/session.jsonl");
    append(&transcript, &row("m1", "2026-11-05T12:00:00Z"));
    let targets = LiveView::new(&board, 1, 2).targets;
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&dir, &targets, 100).is_empty());
    append(&transcript, &row("m2", "2026-11-05T12:00:01Z"));
    assert_eq!(usage_ids(&scanner.scan(&dir, &targets, 200)), ["m2"]);
    assert!(scanner.scan(&dir, &targets, 300).is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_wait_for_the_newline_when_the_appended_line_is_incomplete() {
    let (dir, board) = named_board("cursor-partial");
    let transcript = dir.join("-tmp-project/session.jsonl");
    append(&transcript, &row("m1", "2026-11-05T12:00:00Z"));
    let targets = LiveView::new(&board, 1, 2).targets;
    let mut scanner = Scanner::default();
    scanner.scan(&dir, &targets, 100);
    let whole = row("m2", "2026-11-05T12:00:01Z");
    let (head, tail) = whole.split_at(20);
    append(&transcript, head);
    assert!(scanner.scan(&dir, &targets, 200).is_empty());
    append(&transcript, tail);
    assert_eq!(usage_ids(&scanner.scan(&dir, &targets, 300)), ["m2"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_restart_from_zero_when_a_tracked_transcript_shrinks() {
    let (dir, board) = named_board("cursor-shrink");
    let transcript = dir.join("-tmp-project/session.jsonl");
    append(&transcript, &row("m1", "2026-11-05T12:00:00Z"));
    append(&transcript, &row("m2", "2026-11-05T12:00:01Z"));
    let targets = LiveView::new(&board, 1, 2).targets;
    let mut scanner = Scanner::default();
    scanner.scan(&dir, &targets, 100);
    append(&transcript, &row("m3", "2026-11-05T12:00:02Z"));
    assert_eq!(usage_ids(&scanner.scan(&dir, &targets, 200)), ["m3"]);
    std::fs::write(&transcript, row("m4", "2026-11-05T12:00:03Z")).unwrap();
    assert_eq!(usage_ids(&scanner.scan(&dir, &targets, 300)), ["m4"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_start_files_at_their_current_length_when_the_session_is_first_seen() {
    let (dir, board) = named_board("first-sight");
    let session = dir.join("-tmp-project/session");
    let transcript = dir.join("-tmp-project/session.jsonl");
    let flat = session.join("subagents/agent-a.jsonl");
    let run = session.join("subagents/workflows/wf_x");
    append(&transcript, &row("m1", "2026-11-05T12:00:00Z"));
    append(&flat, &row("a1", "2026-11-05T12:00:00Z"));
    append(&run.join("journal.jsonl"), "{}\n");
    append(
        &run.join("agent-w.jsonl"),
        &row("w1", "2026-11-05T12:00:00Z"),
    );
    let targets = LiveView::new(&board, 1, 2).targets;
    let mut scanner = Scanner::default();
    scanner.workflows(&dir, &targets, now_ms());
    assert!(scanner.scan(&dir, &targets, 100).is_empty());
    append(
        &run.join("agent-w.jsonl"),
        &row("w2", "2026-11-05T12:00:01Z"),
    );
    assert_eq!(usage_ids(&scanner.scan(&dir, &targets, 200)), ["w:w2"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_start_a_file_at_zero_when_it_appears_under_a_live_run() {
    let (dir, board) = named_board("live-run-file");
    let session = dir.join("-tmp-project/session");
    let run = session.join("subagents/workflows/wf_x");
    append(
        &dir.join("-tmp-project/session.jsonl"),
        &row("m1", "2026-11-05T12:00:00Z"),
    );
    let targets = LiveView::new(&board, 1, 2).targets;
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&dir, &targets, 100).is_empty());
    append(&run.join("journal.jsonl"), "{}\n");
    append(
        &run.join("agent-w.jsonl"),
        &row("w1", "2026-11-05T12:00:00Z"),
    );
    assert_eq!(scanner.workflows(&dir, &targets, now_ms()).len(), 1);
    assert_eq!(usage_ids(&scanner.scan(&dir, &targets, 200)), ["w:w1"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_not_walk_subagents_workflows_when_scanning_a_session_with_many_workflow_agents() {
    let (dir, board) = named_board("no-walk");
    let run = dir.join("-tmp-project/session/subagents/workflows/wf_x");
    append(
        &dir.join("-tmp-project/session.jsonl"),
        &row("m1", "2026-11-05T12:00:00Z"),
    );
    for n in 0..300 {
        append(
            &run.join(format!("agent-{n}.meta.json")),
            "{\"agentType\":\"x\"}",
        );
        append(
            &run.join(format!("agent-{n}.jsonl")),
            &row("w", "2026-11-05T12:00:00Z"),
        );
    }
    let targets = LiveView::new(&board, 1, 2).targets;
    let mut scanner = Scanner::default();
    assert!(scanner.scan(&dir, &targets, 100).is_empty());
    assert!(scanner.scan(&dir, &targets, 200).is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_request_a_full_backfill_on_first_sight_only_once() {
    let (dir, board) = named_board("backfill-first");
    append(
        &dir.join("-tmp-project/session.jsonl"),
        &row("m1", "2026-11-05T12:00:00Z"),
    );
    let targets = LiveView::new(&board, 1, 2).targets;
    let mut scanner = Scanner::default().with_markers(dir.join("markers"));
    scanner.scan(&dir, &targets, 100);
    let requests = scanner.take_backfills();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].session, "session");
    assert_eq!(requests[0].dir, dir.join("-tmp-project/session"));
    assert_eq!(requests[0].run, None);
    scanner.scan(&dir, &targets, 200);
    assert!(scanner.take_backfills().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_skip_the_full_backfill_when_the_marker_is_newer_than_the_transcript_and_session_dir() {
    let (dir, board) = named_board("backfill-marker");
    append(
        &dir.join("-tmp-project/session.jsonl"),
        &row("m1", "2026-11-05T12:00:00Z"),
    );
    std::fs::create_dir_all(dir.join("-tmp-project/session")).unwrap();
    let targets = LiveView::new(&board, 1, 2).targets;
    let markers = dir.join("markers");
    std::fs::create_dir_all(&markers).unwrap();
    std::fs::write(markers.join("session"), (now_ms() + 60_000).to_string()).unwrap();
    let mut scanner = Scanner::default().with_markers(markers.clone());
    scanner.scan(&dir, &targets, 100);
    assert!(scanner.take_backfills().is_empty());
    std::fs::write(markers.join("session"), "1").unwrap();
    let mut scanner = Scanner::default().with_markers(markers);
    scanner.scan(&dir, &targets, 100);
    assert_eq!(scanner.take_backfills().len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_produce_the_same_usage_as_backfill_when_both_read_the_same_transcripts() {
    let (dir, board) = named_board("same-keys");
    let session = dir.join("-tmp-project/session");
    let transcript = dir.join("-tmp-project/session.jsonl");
    let flat = session.join("subagents/agent-a.jsonl");
    append(&transcript, "");
    append(&flat, "");
    append(
        &session.join("subagents/agent-a.meta.json"),
        "{\"agentType\":\"x\"}",
    );
    let targets = LiveView::new(&board, 1, 2).targets;
    let mut scanner = Scanner::default();
    scanner.scan(&dir, &targets, 100);
    append(&transcript, &row("m1", "2026-11-05T12:00:00Z"));
    append(&transcript, &row("m2", "2026-11-05T12:00:01Z"));
    append(&flat, &row("a1", "2026-11-05T12:00:02Z"));
    let mut live: Vec<_> = scanner
        .scan(&dir, &targets, 200)
        .into_iter()
        .filter_map(|e| match e.kind {
            EventKind::Usage(u) => Some(u),
            _ => None,
        })
        .collect();
    let request = switchboard::backfill::BackfillRequest {
        harness: switchboard::Harness::Claude,
        key: targets[0].key.process().unwrap(),
        session: "session".into(),
        dir: session,
        run: None,
    };
    let mut backfilled = Vec::new();
    switchboard::backfill::emit(&request, &mut |e| {
        if let EventKind::Usage(u) = e.kind {
            backfilled.push(u);
        }
    });
    live.sort_by(|a, b| a.message.cmp(&b.message));
    backfilled.sort_by(|a, b| a.message.cmp(&b.message));
    assert_eq!(live.len(), 3);
    assert_eq!(live, backfilled);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_title_the_session_at_first_sight_when_the_ai_title_is_older_than_a_megabyte() {
    let (dir, mut board) = named_board("long-title");
    let transcript = dir.join("-tmp-project/session.jsonl");
    append(&transcript, TITLES);
    let filler = row("m", "2026-11-05T12:00:00Z");
    append(
        &transcript,
        &filler.repeat(2 * 1024 * 1024 / filler.len() + 1),
    );
    let view = LiveView::new(&board, 1, 2);
    let mut scanner = Scanner::default();
    let mut events = scanner.scan(&dir, &view.targets, 100);
    assert!(usage_ids(&events).is_empty());
    events.extend(scanner.names(&dir, &view.targets, 100));
    for event in events {
        board.apply(event);
    }
    assert_eq!(board.agents().next().unwrap().title, "Remote cargo tool");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn should_keep_cursors_and_skip_a_second_backfill_when_the_project_dir_is_briefly_missing() {
    let (dir, board) = named_board("transient");
    let project = dir.join("-tmp-project");
    let away = common::scratch(format!("switchboard-away-{}", std::process::id()));
    append(
        &project.join("session.jsonl"),
        &row("m1", "2026-11-05T12:00:00Z"),
    );
    let targets = LiveView::new(&board, 1, 2).targets;
    let mut scanner = Scanner::default();
    scanner.scan(&dir, &targets, 100);
    assert_eq!(scanner.take_backfills().len(), 1);
    std::fs::rename(&project, &away).unwrap();
    assert!(scanner.scan(&dir, &targets, 200).is_empty());
    std::fs::rename(&away, &project).unwrap();
    append(
        &project.join("session.jsonl"),
        &row("m2", "2026-11-05T12:00:01Z"),
    );
    assert_eq!(usage_ids(&scanner.scan(&dir, &targets, 300)), ["m2"]);
    assert!(scanner.take_backfills().is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

fn board_with_run(
    tag: &str,
) -> (
    std::path::PathBuf,
    Switchboard,
    switchboard::process::ProcessKey,
) {
    let (dir, mut board) = named_board(tag);
    let key = board
        .agents()
        .next()
        .unwrap()
        .process()
        .unwrap()
        .process_key();
    board.apply(Event {
        at: 1_000,
        kind: EventKind::ChildObserved(switchboard::model::events::ChildObservation {
            key: key.into(),
            session: "session".into(),
            id: "wf_run".into(),
            label: "workflow".into(),
            start: 1_000,
            last_activity: 1_000,
            end: None,
            blocking: false,
            in_flight: false,
            kind: switchboard::model::events::ChildKind::Workflow,
        }),
    });
    for id in ["a0123456789abcdef", "agent"] {
        board.apply(Event {
            at: 1_000,
            kind: EventKind::WorkerObserved {
                child: switchboard::model::events::ChildObservation {
                    key: key.into(),
                    session: "session".into(),
                    id: id.into(),
                    label: "workflow-subagent".into(),
                    start: 1_000,
                    last_activity: 1_000,
                    end: Some(1_000),
                    blocking: false,
                    in_flight: false,
                    kind: switchboard::model::events::ChildKind::Plain,
                },
                worker: switchboard::model::workflows::Worker {
                    session: "session".into(),
                    id: id.into(),
                    workflow: "wf_run".into(),
                    description: "impl:task".into(),
                    phase: "Implement".into(),
                },
            },
        });
    }
    (dir, board, key)
}

fn tool_hook(key: switchboard::process::ProcessKey, writer: &str, at: i64) -> Event {
    let payload = serde_json::json!({"session_id": "session", "agent_id": writer, "tool_use_id": "t1", "tool_name": "Bash"});
    switchboard::hook::parse(&payload, "PreToolUse", Some(key), at).unwrap()
}

#[test]
fn should_keep_run_delegating_when_its_agents_send_tool_hooks() {
    let (dir, mut board, key) = board_with_run("hb-alive");
    board.apply(tool_hook(key, "a0123456789abcdef", 100_000));
    board.apply(Event {
        at: 200_000,
        kind: EventKind::Tick,
    });
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
}

#[test]
fn should_let_run_expire_when_no_heartbeat_arrives() {
    let (dir, mut board, _) = board_with_run("hb-quiet");
    board.apply(Event {
        at: 200_000,
        kind: EventKind::Tick,
    });
    std::fs::remove_dir_all(&dir).unwrap();
    assert_ne!(
        board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
}

#[test]
fn should_revive_expired_run_when_a_tool_hook_arrives_within_the_stall_cap() {
    let (dir, mut board, key) = board_with_run("hb-revive");
    board.apply(Event {
        at: 200_000,
        kind: EventKind::Tick,
    });
    board.apply(tool_hook(key, "agent", 300_000));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
}

#[test]
fn should_not_revive_run_when_tool_hook_comes_from_main_thread() {
    let (dir, mut board, key) = board_with_run("hb-main");
    board.apply(Event {
        at: 200_000,
        kind: EventKind::Tick,
    });
    board.apply(tool_hook(key, "", 300_000));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_ne!(
        board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
}

#[test]
fn should_not_revive_run_when_it_has_been_silent_past_the_stall_cap() {
    let (dir, mut board, key) = board_with_run("hb-stalled");
    board.apply(tool_hook(key, "agent", 1_000 + 30 * 60_000 + 1));
    board.apply(Event {
        at: 1_000 + 31 * 60_000,
        kind: EventKind::Tick,
    });
    std::fs::remove_dir_all(&dir).unwrap();
    assert_ne!(
        board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
}

fn child(key: switchboard::process::ProcessKey, id: &str, last: i64, end: Option<i64>) -> Event {
    Event {
        at: last,
        kind: EventKind::ChildObserved(switchboard::model::events::ChildObservation {
            key: key.into(),
            session: "session".into(),
            id: id.into(),
            label: "agent".into(),
            start: last,
            last_activity: last,
            end,
            blocking: false,
            in_flight: false,
            kind: switchboard::model::events::ChildKind::Plain,
        }),
    }
}

fn counts(board: &Switchboard) -> (usize, u64) {
    let view = LiveView::new(board, 1, 2);
    (view.targets[0].children, view.targets[0].children_seen)
}

#[test]
fn should_count_only_running_children_when_some_have_finished() {
    let (dir, mut board) = named_board("count-live");
    let key = board
        .agents()
        .next()
        .unwrap()
        .process()
        .unwrap()
        .process_key();
    board.apply(child(key, "a", 1_000, None));
    board.apply(child(key, "b", 1_000, Some(2_000)));
    board.apply(child(key, "c", 1_000, None));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(counts(&board), (2, 3));
}

#[test]
fn should_not_count_seen_twice_when_child_is_observed_again() {
    let (dir, mut board) = named_board("count-again");
    let key = board
        .agents()
        .next()
        .unwrap()
        .process()
        .unwrap()
        .process_key();
    board.apply(child(key, "a", 1_000, None));
    board.apply(child(key, "a", 5_000, None));
    board.apply(child(key, "a", 6_000, Some(6_000)));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(counts(&board), (0, 1));
}

#[test]
fn should_keep_counting_past_the_child_cap_when_many_children_roll_through() {
    let (dir, mut board) = named_board("count-many");
    let key = board
        .agents()
        .next()
        .unwrap()
        .process()
        .unwrap()
        .process_key();
    for i in 0..300i64 {
        let at = 1_000 + i * 200_000;
        board.apply(child(key, &format!("agent-{i}"), at, Some(at + 1)));
    }
    board.apply(child(key, "last", 1_000 + 300 * 200_000, None));
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(counts(&board), (1, 301));
}

#[test]
fn should_stop_counting_child_as_running_when_it_goes_quiet() {
    let (dir, mut board) = named_board("count-quiet");
    let key = board
        .agents()
        .next()
        .unwrap()
        .process()
        .unwrap()
        .process_key();
    board.apply(child(key, "a", 1_000, None));
    board.apply(Event {
        at: 200_000,
        kind: EventKind::Tick,
    });
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(counts(&board), (0, 1));
}

#[test]
fn should_count_each_child_once_when_evicted_children_are_observed_again() {
    let (dir, mut board) = named_board("count-evicted");
    let key = board
        .agents()
        .next()
        .unwrap()
        .process()
        .unwrap()
        .process_key();
    for round in 0..3i64 {
        for i in 0..200i64 {
            let at = 1_000 + (round * 200 + i) * 200_000;
            board.apply(child(key, &format!("agent-{i}"), at, Some(at + 1)));
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(counts(&board).1, 200);
}

fn detected_board(tag: &str) -> (std::path::PathBuf, Switchboard) {
    let dir = common::scratch(format!("switchboard-link-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 7,
        boot: 1,
        parent: None,
    };
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(p),
    });
    (dir, board)
}

fn linked_session(tag: &str, record: &str) -> Option<String> {
    let (dir, mut board) = detected_board(tag);
    std::fs::write(dir.join("42.json"), record).unwrap();
    let view = LiveView::new(&board, 1, 2);
    for event in Scanner::default().links(&dir, &view.targets, 100) {
        assert!(matches!(event.kind, EventKind::SessionStart { .. }));
        board.apply(event);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    board.agents().next().unwrap().session.clone()
}

#[test]
fn should_link_session_from_file_when_pid_and_proc_start_match() {
    let record = r#"{"pid":42,"procStart":"7","sessionId":"session"}"#;
    assert_eq!(linked_session("match", record).as_deref(), Some("session"));
}

#[test]
fn should_not_link_session_from_file_when_proc_start_differs() {
    let record = r#"{"pid":42,"procStart":"8","sessionId":"session"}"#;
    assert_eq!(linked_session("reused", record), None);
}

#[test]
fn should_not_replace_linked_session_when_session_file_is_older_than_the_binding() {
    let (dir, mut board) = named_board("keep");
    let record = r#"{"pid":42,"procStart":"7","sessionId":"other","updatedAt":1}"#;
    std::fs::write(dir.join("42.json"), record).unwrap();
    let view = LiveView::new(&board, 1, 2);
    for event in Scanner::default().links(&dir, &view.targets, 100) {
        board.apply(event);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(
        board.agents().next().unwrap().session.as_deref(),
        Some("session")
    );
}

#[test]
fn should_roll_over_to_the_new_session_when_session_file_changes_after_clear() {
    let (dir, mut board) = named_board("clear");
    let record = r#"{"pid":42,"procStart":"7","sessionId":"cleared","updatedAt":50}"#;
    std::fs::write(dir.join("42.json"), record).unwrap();
    let view = LiveView::new(&board, 1, 2);
    for event in Scanner::default().links(&dir, &view.targets, 100) {
        assert_eq!(event.at, 50);
        board.apply(event);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.session.as_deref(), Some("cleared"));
    assert_eq!(agent.previous.len(), 1);
    assert_eq!(agent.previous[0].0, "session");
}

#[test]
fn should_emit_no_link_when_session_file_matches_the_linked_session() {
    let (dir, board) = named_board("linked");
    let record = r#"{"pid":42,"procStart":"7","sessionId":"session","updatedAt":50}"#;
    std::fs::write(dir.join("42.json"), record).unwrap();
    let view = LiveView::new(&board, 1, 2);
    let events = Scanner::default().links(&dir, &view.targets, 100);
    std::fs::remove_dir_all(&dir).unwrap();
    assert!(events.is_empty());
}

#[test]
fn should_emit_a_rejected_link_once_when_the_stale_file_is_unchanged() {
    let (dir, board) = named_board("stale-once");
    let record = r#"{"pid":42,"procStart":"7","sessionId":"other","updatedAt":1}"#;
    std::fs::write(dir.join("42.json"), record).unwrap();
    let view = LiveView::new(&board, 1, 2);
    let mut scanner = Scanner::default();
    let first = scanner.links(&dir, &view.targets, 100);
    let second = scanner.links(&dir, &view.targets, 200);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(first.len(), 1);
    assert!(second.is_empty());
}

struct Scratch(std::path::PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const PARKED: &str =
    r#"{"pid":42,"procStart":"7","sessionId":"session","updatedAt":50,"parkedJobId":"job1"}"#;
const JOB: &str = r#"{"pid":99,"procStart":"9","sessionId":"job-session","jobId":"job1","kind":"bg","name":"job title","nameSource":"auto"}"#;

fn parked_board(tag: &str, own: &str, others: &[(&str, &str)]) -> (Scratch, Switchboard) {
    let (dir, mut board) = named_board(&format!("parked-{tag}"));
    let scratch = Scratch(dir);
    std::fs::write(scratch.0.join("42.json"), own).unwrap();
    for (name, record) in others {
        std::fs::write(scratch.0.join(name), record).unwrap();
    }
    let view = LiveView::new(&board, 1, 2);
    let mut scanner = Scanner::default();
    let mut events = scanner.links(&scratch.0, &view.targets, 100);
    for event in events.drain(..) {
        board.apply(event);
    }
    let view = LiveView::new(&board, 1, 2);
    for event in scanner.names(&scratch.0, &view.targets, 100) {
        board.apply(event);
    }
    (scratch, board)
}

fn job_hook(action: Action, tool: Option<&str>) -> Event {
    Event {
        at: 200,
        kind: EventKind::Hook(Hook {
            key: Some(switchboard::model::agents::AgentKey::Process(
                switchboard::process::ProcessKey {
                    pid: 77,
                    starttime: 3,
                    boot: 1,
                },
            )),
            session: "job-session".into(),
            writer: "".into(),
            correlation: tool.map(|_| "call".into()),
            action,
            user_input: false,
            label: None,
            tool: tool.map(str::to_owned),
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

#[test]
fn should_link_the_job_session_when_the_terminal_process_parked_its_session() {
    let (_dir, board) = parked_board("link", PARKED, &[("99.json", JOB)]);
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.session.as_deref(), Some("job-session"));
    assert_eq!(agent.previous[0].0, "session");
}

#[test]
fn should_show_working_when_a_parked_job_hook_arrives_keyed_to_the_claude_daemon() {
    let (_dir, mut board) = parked_board("working", PARKED, &[("99.json", JOB)]);
    assert!(board.apply(job_hook(Action::ToolStart, Some("Bash"))));
    assert_eq!(
        board.agents().next().unwrap().spans.status(),
        Status::Working
    );
    assert!(board.apply(job_hook(Action::RunEnd, None)));
    assert_eq!(board.agents().next().unwrap().spans.status(), Status::Idle);
}

#[test]
fn should_stay_idle_when_a_job_hook_arrives_and_the_session_was_never_linked() {
    let (_dir, mut board) = parked_board("unlinked", PARKED, &[]);
    assert!(!board.apply(job_hook(Action::ToolStart, Some("Bash"))));
    assert_eq!(board.agents().next().unwrap().spans.status(), Status::Idle);
}

#[test]
fn should_title_from_the_job_record_when_the_session_is_parked() {
    let (_dir, board) = parked_board("title", PARKED, &[("99.json", JOB)]);
    assert_eq!(board.agents().next().unwrap().title, "job title");
}

#[test]
fn should_keep_the_own_session_when_no_record_carries_the_parked_job_id() {
    let other = r#"{"pid":99,"procStart":"9","sessionId":"job-session","jobId":"job2"}"#;
    let (_dir, board) = parked_board("missing", PARKED, &[("99.json", other)]);
    assert_eq!(
        board.agents().next().unwrap().session.as_deref(),
        Some("session")
    );
}

#[test]
fn should_keep_the_own_session_when_the_parked_job_id_is_empty_or_not_a_string() {
    for (tag, value) in [
        ("empty", r#""""#),
        ("number", "5"),
        ("null", "null"),
        ("list", "[]"),
    ] {
        let own = format!(
            r#"{{"pid":42,"procStart":"7","sessionId":"session","updatedAt":50,"parkedJobId":{value}}}"#
        );
        let empty = r#"{"pid":99,"procStart":"9","sessionId":"job-session","jobId":""}"#;
        let (_dir, board) = parked_board(tag, &own, &[("99.json", JOB), ("98.json", empty)]);
        assert_eq!(
            board.agents().next().unwrap().session.as_deref(),
            Some("session"),
            "{tag}"
        );
    }
}

#[test]
fn should_skip_unreadable_records_when_searching_for_the_parked_job() {
    let others = [
        ("1.json", "{"),
        ("2.json", "[]"),
        ("3.json", r#"{"jobId":5}"#),
        ("99.txt", r#"{"sessionId":"wrong","jobId":"job1"}"#),
        ("99.json", JOB),
    ];
    let (dir, board) = parked_board("junk", PARKED, &others);
    std::fs::create_dir(dir.0.join("dir.json")).unwrap();
    assert_eq!(
        board.agents().next().unwrap().session.as_deref(),
        Some("job-session")
    );
}

#[test]
fn should_not_link_when_the_job_session_id_is_unsafe() {
    let job = r#"{"pid":99,"procStart":"9","sessionId":"../escape","jobId":"job1"}"#;
    let (_dir, board) = parked_board("unsafe", PARKED, &[("99.json", job)]);
    assert_eq!(
        board.agents().next().unwrap().session.as_deref(),
        Some("session")
    );
}

#[test]
fn should_return_to_the_own_session_when_the_job_is_no_longer_parked() {
    let (dir, mut board) = parked_board("unpark", PARKED, &[("99.json", JOB)]);
    let own = r#"{"pid":42,"procStart":"7","sessionId":"session","updatedAt":150}"#;
    std::fs::write(dir.0.join("42.json"), own).unwrap();
    let view = LiveView::new(&board, 1, 2);
    for event in Scanner::default().links(&dir.0, &view.targets, 300) {
        board.apply(event);
    }
    assert_eq!(
        board.agents().next().unwrap().session.as_deref(),
        Some("session")
    );
}

#[test]
fn should_report_a_codex_usage_limit_from_the_rollout_tail() {
    let (dir, board) = named_board_for("codex-limit", Harness::Codex);
    let sessions = dir.join("sessions/2026/11/07");
    std::fs::create_dir_all(&sessions).unwrap();
    let rollout = sessions.join("rollout-2026-11-07T09-52-20-session.jsonl");
    let limit = "{\"timestamp\":\"2026-11-07T18:35:53Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"task_complete\",\"error\":{\"message\":\"You've hit your usage limit.\",\"codex_error_info\":\"usage_limit_exceeded\"}}}\n";
    std::fs::write(&rollout, limit).unwrap();
    let view = LiveView::new(&board, 1, 2);
    let mut scanner = Scanner::default();
    let first = scanner.codex_limits(&dir.join("sessions"), &view.targets, 100);
    assert!(matches!(
        first.as_slice(),
        [Event {
            kind: EventKind::Hook(Hook {
                action: Action::RunLimited,
                ..
            }),
            ..
        }]
    ));
    assert!(
        scanner
            .codex_limits(&dir.join("sessions"), &view.targets, 200)
            .is_empty()
    );

    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&rollout)
        .unwrap();
    file.write_all(b"{\"timestamp\":\"2026-11-07T18:40:00Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"task_started\"}}\n").unwrap();
    let resumed = scanner.codex_limits(&dir.join("sessions"), &view.targets, 300);
    assert!(matches!(
        resumed.as_slice(),
        [Event {
            kind: EventKind::Hook(Hook {
                action: Action::RunStart,
                ..
            }),
            ..
        }]
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}
