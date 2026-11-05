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
