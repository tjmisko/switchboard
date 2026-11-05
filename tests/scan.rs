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
    let dir = std::env::temp_dir().join(format!("switchboard-names-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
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
