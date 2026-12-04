use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard, codex, journal,
    model::events::{Action, BlockSighting, Event, EventKind, Hook},
    process::ProcessKey,
    route::WindowHint,
    terminal::{self, Pane, PaneHandle, Terminal},
    wire,
};

fn key() -> ProcessKey {
    ProcessKey {
        pid: 42,
        starttime: 1,
        boot: 1,
    }
}

fn hook(action: Action, id: Option<&str>, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key().into()),
            session: "s".into(),
            writer: String::new(),
            correlation: id.map(Into::into),
            action,
            user_input: false,
            label: None,
            tool: Some("exec_command".into()),
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

fn title(blocked: Option<bool>, pane: &str, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::BlockSighting(BlockSighting {
            key: key().into(),
            session: "s".into(),
            pane: pane.into(),
            blocked,
        }),
    }
}

fn detect() -> Event {
    Event {
        at: 1,
        kind: EventKind::ProcessDetect(Process {
            pid: 42,
            starttime: 1,
            boot: 1,
            ppid: 1,
            tty: 5,
            harness: Harness::Codex,
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            parent: None,
        }),
    }
}

fn board() -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(detect());
    board.apply(hook(Action::RunStart, None, 10));
    board.apply(hook(Action::AttentionRaise, Some("call"), 20));
    board
}

fn status(board: &Switchboard) -> Status {
    board.agents().next().unwrap().spans.status()
}

fn open(board: &Switchboard) -> usize {
    board
        .agents()
        .next()
        .unwrap()
        .spans
        .attention
        .iter()
        .filter(|s| s.end.is_none())
        .count()
}

#[test]
fn should_clear_before_the_approved_command_finishes() {
    let mut board = board();
    board.apply(title(Some(true), "pane", 30));
    assert_eq!(status(&board), Status::Permission);
    assert!(board.apply(title(Some(false), "pane", 40)));
    assert_eq!(open(&board), 0);
    assert_eq!(status(&board), Status::Working);
    assert!(
        board
            .agents()
            .next()
            .unwrap()
            .spans
            .activity
            .iter()
            .any(|s| s.end.is_none())
    );
    board.apply(hook(Action::AttentionClear, Some("call"), 60_000));
    assert_eq!(status(&board), Status::Working);
    board.apply(hook(Action::RunEnd, None, 70_000));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_require_a_blocked_sample_after_the_request_opened() {
    let mut board = board();
    board.apply(title(Some(false), "pane", 25));
    assert_eq!(open(&board), 1);
    board.apply(title(Some(true), "pane", 15));
    board.apply(title(Some(false), "pane", 30));
    assert_eq!(open(&board), 1);
}

#[test]
fn should_disarm_after_a_missing_or_empty_title_or_changed_pane() {
    for (blocked, pane) in [(None, "pane"), (None, ""), (Some(false), "other")] {
        let mut board = board();
        board.apply(title(Some(true), "pane", 30));
        board.apply(title(blocked, pane, 40));
        board.apply(title(Some(false), "pane", 50));
        assert_eq!(open(&board), 1);
        board.apply(title(Some(true), "pane", 60));
        board.apply(title(Some(false), "pane", 70));
        assert_eq!(open(&board), 0);
    }
}

#[test]
fn should_ignore_old_normal_samples_and_newer_requests() {
    let mut board = board();
    board.apply(title(Some(true), "pane", 30));
    board.apply(title(Some(false), "pane", 29));
    assert_eq!(open(&board), 1);
    board.apply(hook(Action::AttentionRaise, Some("second"), 35));
    board.apply(title(Some(false), "pane", 40));
    assert_eq!(open(&board), 1);
    let spans = &board.agents().next().unwrap().spans;
    assert_eq!(
        spans
            .attention
            .iter()
            .find(|s| s.end.is_none())
            .unwrap()
            .correlation
            .as_deref(),
        Some("second")
    );
}

#[test]
fn should_keep_multiple_requests_until_the_title_clears() {
    let mut board = board();
    board.apply(hook(Action::AttentionRaise, Some("second"), 25));
    board.apply(title(Some(true), "pane", 30));
    board.apply(hook(Action::AttentionClear, Some("call"), 35));
    board.apply(title(Some(true), "pane", 40));
    assert_eq!(status(&board), Status::Permission);
    board.apply(title(Some(false), "pane", 50));
    assert_eq!(open(&board), 0);
}

#[test]
fn should_leave_child_attention_alone() {
    let mut board = board();
    let mut child = hook(Action::AttentionRaise, Some("child-call"), 25);
    if let EventKind::Hook(h) = &mut child.kind {
        h.writer = "child".into();
    }
    board.apply(child);
    board.apply(title(Some(true), "pane", 30));
    board.apply(title(Some(false), "pane", 40));
    assert_eq!(open(&board), 1);
    assert_eq!(status(&board), Status::Permission);
}

#[test]
fn should_clear_requests_without_a_call_id_and_reject_late_onsets() {
    let mut board = board();
    board.apply(hook(Action::AttentionRaise, None, 25));
    board.apply(title(Some(true), "pane", 30));
    board.apply(title(Some(false), "pane", 40));
    board.apply(hook(Action::AttentionRaise, Some("call"), 21));
    board.apply(hook(Action::AttentionRaise, None, 26));
    assert_eq!(open(&board), 0);
    board.apply(hook(Action::AttentionRaise, Some("call"), 50));
    assert_eq!(open(&board), 1);
    board.apply(title(Some(false), "pane", 60));
    assert_eq!(open(&board), 1);
}

#[test]
fn should_not_transfer_an_answer_edge_across_session_or_process_lifetimes() {
    let mut board = board();
    board.apply(title(Some(true), "pane", 30));
    board.apply(Event {
        at: 35,
        kind: EventKind::SessionStart {
            key: key().into(),
            session: "new".into(),
        },
    });
    let mut onset = hook(Action::AttentionRaise, Some("call"), 36);
    if let EventKind::Hook(h) = &mut onset.kind {
        h.session = "new".into();
    }
    board.apply(onset);
    board.apply(title(Some(false), "pane", 40));
    assert_eq!(open(&board), 1);
    let mut sample = title(Some(false), "pane", 50);
    if let EventKind::BlockSighting(t) = &mut sample.kind {
        t.session = "new".into();
        let held = t.key.process().unwrap();
        t.key = switchboard::model::agents::AgentKey::Process(switchboard::process::ProcessKey {
            starttime: 2,
            ..held
        });
    }
    board.apply(sample);
    assert_eq!(open(&board), 1);
}

#[test]
fn should_not_resume_a_turn_that_already_ended_or_was_limited() {
    for end in [Action::RunEnd, Action::RunFailed, Action::RunLimited] {
        let mut board = board();
        board.apply(title(Some(true), "pane", 30));
        board.apply(hook(end, None, 35));
        let before = status(&board);
        board.apply(title(Some(false), "pane", 40));
        assert_eq!(status(&board), before);
        assert_ne!(status(&board), Status::Working);
    }
}

#[test]
fn should_preserve_herdr_authority_while_retiring_the_hook_latch() {
    let mut board = board();
    board.apply(Event {
        at: 25,
        kind: EventKind::StatusClaims(switchboard::model::events::StatusClaims {
            source: "herdr",
            claims: [(
                switchboard::model::location::Location::Tty(5),
                Status::Permission,
            )]
            .into(),
        }),
    });
    board.apply(title(Some(true), "pane", 30));
    board.apply(title(Some(false), "pane", 40));
    assert_eq!(open(&board), 0);
    assert_eq!(status(&board), Status::Permission);
    board.apply(Event {
        at: 45,
        kind: EventKind::StatusClaims(switchboard::model::events::StatusClaims {
            source: "herdr",
            claims: [(
                switchboard::model::location::Location::Tty(5),
                Status::Working,
            )]
            .into(),
        }),
    });
    assert_eq!(status(&board), Status::Working);
    board.apply(Event {
        at: 50,
        kind: EventKind::StatusClaims(switchboard::model::events::StatusClaims {
            source: "herdr",
            claims: Default::default(),
        }),
    });
    assert_eq!(status(&board), Status::Working);
}

#[cfg(feature = "history")]
#[test]
fn should_journal_only_resolutions_and_keep_them_closed_on_replay() {
    let mut board = Switchboard::new();
    let mut entries = Vec::new();
    for event in [
        detect(),
        hook(Action::RunStart, None, 10),
        hook(Action::AttentionRaise, Some("call"), 20),
        title(Some(true), "pane", 30),
        title(Some(false), "pane", 40),
    ] {
        journal::apply(&mut board, event, &mut entries);
    }
    assert_eq!(entries.len(), 4);
    assert_eq!(entries.last().unwrap().0, Some(key().into()));
    assert!(matches!(
        entries.last().unwrap().1.kind,
        EventKind::AttentionAnswered(_)
    ));
    let mut conn = switchboard::history::open(std::path::Path::new(":memory:")).unwrap();
    journal::write(&mut conn, &entries).unwrap();
    let replayed = journal::replay(journal::read_live(&conn).unwrap());
    assert_eq!(open(&replayed), 0);
    assert_eq!(status(&replayed), Status::Working);
}

#[test]
fn should_not_remember_blocked_samples_across_restart() {
    let mut board = Switchboard::new();
    let mut entries = Vec::new();
    for event in [
        detect(),
        hook(Action::RunStart, None, 10),
        hook(Action::AttentionRaise, Some("call"), 20),
        title(Some(true), "pane", 30),
    ] {
        journal::apply(&mut board, event, &mut entries);
    }
    let mut board = journal::replay(entries.into_iter().map(|(_, e)| e).collect());
    board.apply(title(Some(false), "pane", 40));
    assert_eq!(open(&board), 1);
}

#[test]
fn should_recognize_codex_blocked_titles_and_treat_empty_titles_as_unknown() {
    for title in ["[ ! ] Action Required | codex", " Waiting for approval "] {
        assert_eq!(codex::title_blocked(title), Some(true));
    }
    for title in ["⠋ codex", "codex"] {
        assert_eq!(codex::title_blocked(title), Some(false));
    }
    assert_eq!(codex::title_blocked("  "), None);
}

#[test]
fn should_keep_cached_routes_but_drop_their_titles() {
    let pane = Pane {
        tty: 5,
        terminal: Terminal::WezTerm,
        handle: PaneHandle::WezTerm {
            socket: Some("/tmp/test".into()),
            gui: None,
            window: 0,
            pane: 1,
        },
        window: WindowHint::Pid(1),
        focused: true,
        tab: 0,
        col: 0,
        row: 0,
        title: "[ ! ] Action Required".into(),
    };
    let key = "codex-title-cache-test";
    assert!(
        !terminal::last_good_panes(key, Ok(vec![pane])).unwrap()[0]
            .title
            .is_empty()
    );
    let cached = terminal::last_good_panes(key, Err(std::io::ErrorKind::TimedOut.into())).unwrap();
    assert_eq!(cached[0].tty, 5);
    assert!(cached[0].title.is_empty());
}

#[test]
fn should_disarm_on_suspend_even_if_it_resumes_between_polls() {
    let mut board = board();
    board.apply(title(Some(true), "pane", 30));
    for (at, suspended) in [(35, true), (36, false)] {
        board.apply(Event {
            at,
            kind: EventKind::ProcessSuspend {
                key: key(),
                suspended,
            },
        });
    }
    board.apply(title(Some(false), "pane", 40));
    assert_eq!(open(&board), 1);
}

#[test]
fn should_reject_invalid_resolution_records() {
    use switchboard::model::events::AttentionAnswered;
    let answer = Event {
        at: 40,
        kind: EventKind::AttentionAnswered(AttentionAnswered {
            key: key().into(),
            session: "s".into(),
            start: 20,
            correlation: None,
        }),
    };
    let bytes = wire::encode(&answer).unwrap();
    let decoded = wire::decode(&bytes).unwrap();
    let EventKind::AttentionAnswered(a) = decoded.kind else {
        panic!()
    };
    assert_eq!(a.start, 20);
    assert_eq!(a.correlation, None);
    for end in 0..bytes.len() {
        let truncated = &bytes[..end];
        assert!(wire::decode(truncated).is_err());
    }
    let mut future = bytes;
    future[38..46].copy_from_slice(&50i64.to_le_bytes());
    assert!(wire::decode(&future).is_err());
}
