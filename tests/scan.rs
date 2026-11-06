use switchboard::{
    Harness, Process, Switchboard,
    events::{Action, Event, EventKind, Hook},
    live::LiveView,
    scan::Scanner,
};

#[test]
fn claude_artifacts_supply_children_and_keyed_usage() {
    let dir = std::env::temp_dir().join(format!("switchboard-scan-{}", std::process::id()));
    let project = dir.join("-tmp-project");
    let children = project.join("session/subagents");
    std::fs::create_dir_all(&children).unwrap();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: procfs::process::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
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
            key: Some(key),
            session: "session".into(),
            writer: "".into(),
            correlation: None,
            action: Action::RunEnd,
            user_input: false,
            label: None,
            tool: None,
        }),
    });
    let row = "{\"timestamp\":\"2026-11-05T12:00:00Z\",\"message\":{\"id\":\"m1\",\"model\":\"test\",\"usage\":{\"input_tokens\":10,\"output_tokens\":2},\"stop_reason\":null}}\n";
    std::fs::write(project.join("session.jsonl"), row).unwrap();
    std::fs::write(
        children.join("agent-child.meta.json"),
        "{\"agentType\":\"Explore\"}",
    )
    .unwrap();
    std::fs::write(children.join("agent-child.jsonl"), row).unwrap();
    let view = LiveView::new(&board, 1, 2);
    let mut scanner = Scanner::default();
    let events = scanner.scan(&dir, &view.targets, 100);
    assert_eq!(events.len(), 3);
    for event in events {
        let bytes = switchboard::wire::encode(&event).unwrap();
        assert_eq!(
            format!("{event:?}"),
            format!("{:?}", switchboard::wire::decode(&bytes).unwrap())
        );
        board.apply(event);
    }
    assert_eq!(board.usage().count(), 2);
    assert_eq!(board.usage().map(|u| u.tokens[0]).sum::<u64>(), 20);
    assert_eq!(board.agents().next().unwrap().spans.status(), 4);
    assert!(scanner.scan(&dir, &view.targets, 200).is_empty());
    let last = board.agents().next().unwrap().spans.children["child"].last_activity;
    board.apply(Event {
        at: last + 120_000,
        kind: EventKind::Tick,
    });
    assert_eq!(board.agents().next().unwrap().spans.status(), 2);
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
    let dir = std::env::temp_dir().join(format!("switchboard-names-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness,
        cwd: Some("/tmp/project".into()),
        state: procfs::process::ProcState::Sleeping,
        starttime: 7,
        boot: 1,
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
            key: Some(key),
            session: "session".into(),
            writer: "".into(),
            correlation: None,
            action: Action::RunEnd,
            user_input: false,
            label: None,
            tool: None,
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
            },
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
    let key = board.agents().next().unwrap().process.process_key();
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
    assert_eq!(claude_title("ai-derived", Some(record), Some(TITLES)), "Remote cargo tool");
}

#[test]
fn should_prefer_user_name_over_ai_title_when_session_was_renamed() {
    let record = r#"{"pid":42,"procStart":"7","sessionId":"session","name":"my-name","nameSource":"user"}"#;
    assert_eq!(claude_title("ai-user", Some(record), Some(TITLES)), "my-name");
}

#[test]
fn should_use_ai_title_when_session_file_is_missing() {
    assert_eq!(claude_title("ai-nofile", None, Some(TITLES)), "Remote cargo tool");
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
    assert_eq!(claude_title("ai-blank", Some(record), Some(blank)), "claude");
}
