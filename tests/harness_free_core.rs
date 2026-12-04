#![cfg(feature = "history")]
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    history::Message,
    model::events::{Action, BlockSighting, Event, EventKind, Hook, Snapshot},
    process::ProcessKey,
};

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 7,
        boot: 1,
    }
}

fn detect(pid: i32, harness: Harness) -> Event {
    Event {
        at: 1,
        kind: EventKind::ProcessDetect(Process {
            pid,
            ppid: 1,
            tty: pid,
            harness,
            cwd: Some("/tmp/project".into()),
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 7,
            boot: 1,
            parent: None,
        }),
    }
}

fn hook(
    pid: Option<i32>,
    session: &str,
    action: Action,
    correlation: Option<&str>,
    at: i64,
) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: pid.map(key).map(Into::into),
            session: session.into(),
            writer: String::new(),
            correlation: correlation.map(Into::into),
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

fn sighting(blocked: Option<bool>, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::BlockSighting(BlockSighting {
            key: key(42).into(),
            session: "s".into(),
            pane: "pane".into(),
            blocked,
        }),
    }
}

fn snapshot(session: &str, since: i64, at: i64, status: Status) -> Event {
    Event {
        at,
        kind: EventKind::SessionSnapshot(Snapshot {
            key: key(42).into(),
            session: session.into(),
            previous: None,
            since,
            status,
            user_input: false,
        }),
    }
}

fn open_requests(board: &Switchboard) -> Vec<Option<String>> {
    board
        .agents()
        .next()
        .unwrap()
        .spans
        .attention
        .iter()
        .filter(|s| s.end.is_none())
        .map(|s| s.correlation.clone())
        .collect()
}

fn working_codex() -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(detect(42, Harness::Codex));
    board.apply(hook(Some(42), "s", Action::RunStart, None, 10));
    board.apply(hook(
        Some(42),
        "s",
        Action::AttentionRaise,
        Some("first"),
        20,
    ));
    board
}

#[test]
fn should_answer_only_the_requests_open_at_the_blocked_sighting_when_the_session_is_later_seen_unblocked()
 {
    let mut board = working_codex();
    board.apply(hook(
        Some(42),
        "s",
        Action::AttentionRaise,
        Some("second"),
        25,
    ));
    board.apply(sighting(Some(true), 30));
    board.apply(hook(
        Some(42),
        "s",
        Action::AttentionRaise,
        Some("third"),
        35,
    ));
    board.apply(sighting(Some(false), 40));
    assert_eq!(open_requests(&board), vec![Some("third".to_string())]);
}

#[test]
fn should_not_answer_a_request_that_opened_after_the_blocked_sighting() {
    let mut board = working_codex();
    board.apply(sighting(Some(true), 30));
    board.apply(hook(
        Some(42),
        "s",
        Action::AttentionClear,
        Some("first"),
        32,
    ));
    board.apply(hook(
        Some(42),
        "s",
        Action::AttentionRaise,
        Some("later"),
        35,
    ));
    board.apply(sighting(Some(false), 40));
    assert_eq!(open_requests(&board), vec![Some("later".to_string())]);
}

#[test]
fn should_ignore_a_closing_hook_that_would_bind_a_session_when_the_harness_binds_only_on_opening_hooks()
 {
    for action in [
        Action::RunEnd,
        Action::RunFailed,
        Action::RunLimited,
        Action::SessionEnd,
        Action::AttentionClear,
    ] {
        let mut board = Switchboard::new();
        board.apply(detect(42, Harness::Codex));
        board.apply(hook(Some(42), "s", action.clone(), None, 10));
        assert_eq!(board.agents().next().unwrap().session, None, "{action:?}");
        let mut board = Switchboard::new();
        board.apply(detect(42, Harness::Claude));
        board.apply(hook(Some(42), "s", action.clone(), None, 10));
        assert_eq!(
            board.agents().next().unwrap().session.as_deref(),
            Some("s"),
            "{action:?}"
        );
    }
}

#[test]
fn should_bind_a_session_when_an_opening_hook_arrives_for_a_harness_that_binds_only_on_opening_hooks()
 {
    let mut board = Switchboard::new();
    board.apply(detect(42, Harness::Codex));
    board.apply(hook(Some(42), "s", Action::SessionStart, None, 10));
    assert_eq!(board.agents().next().unwrap().session.as_deref(), Some("s"));
}

#[test]
fn should_replay_unbound_hooks_from_the_snapshot_time_when_a_snapshot_binds_their_session() {
    let mut board = Switchboard::new();
    board.apply(detect(42, Harness::Codex));
    board.apply(hook(None, "s", Action::RunStart, None, 3));
    board.apply(hook(None, "s", Action::RunStart, None, 12));
    board.apply(hook(None, "s", Action::RunEnd, None, 18));
    assert_eq!(board.agents().next().unwrap().session, None);
    board.apply(snapshot("s", 10, 20, Status::Idle));
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.session.as_deref(), Some("s"));
    let activity: Vec<_> = agent
        .spans
        .activity
        .iter()
        .map(|s| (s.start, s.end))
        .collect();
    assert_eq!(activity, vec![(12, Some(18))]);
}

#[test]
fn should_report_the_per_harness_rules_when_every_harness_is_asked() {
    assert!(!Harness::Codex.rules().binds_on_closing_hook);
    assert!(Harness::Claude.rules().rescans_on_run_end);
    assert!(!Harness::Pi.rules().rescans_on_run_end);
}

#[test]
fn should_report_a_harness_as_not_live_when_its_process_does_not_exist() {
    let gone = ProcessKey {
        pid: i32::MAX,
        starttime: 1,
        boot: 1,
    };
    assert!(!Harness::Pi.still_live(gone));
    assert!(!Harness::Codex.still_live(gone));
}

#[tokio::test]
async fn should_drop_a_snapshot_before_journaling_when_its_process_is_no_longer_live() {
    let mut board = Switchboard::new();
    board.apply(detect(42, Harness::Codex));
    let (events, inbox) = tokio::sync::mpsc::channel(64);
    let (views, _live) = tokio::sync::watch::channel(Default::default());
    let (_queries, query_inbox) = tokio::sync::mpsc::channel(1);
    let (history, written) = std::sync::mpsc::channel();
    let task = tokio::spawn(switchboard::model::ingest::run(
        board,
        inbox,
        views,
        query_inbox,
        Default::default(),
        switchboard::history::History::detached(history),
        Default::default(),
    ));
    let now = chrono::Utc::now().timestamp_millis();
    events
        .send(hook(Some(42), "s", Action::RunStart, None, now))
        .await
        .unwrap();
    events
        .send(snapshot("s", now, now, Status::Idle))
        .await
        .unwrap();
    drop(events);
    task.await.unwrap().unwrap();
    let kinds: Vec<u8> = written
        .try_iter()
        .filter_map(|record| match record {
            Message::Journal(entries) => Some(entries),
            _ => None,
        })
        .flatten()
        .map(|(_, event)| switchboard::wire::encode(&event).unwrap()[1])
        .collect();
    assert!(kinds.contains(&3), "the hook is journaled: {kinds:?}");
    assert!(!kinds.contains(&12), "the snapshot is dropped: {kinds:?}");
}
