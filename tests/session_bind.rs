use switchboard::model::agents::AgentKey;
use switchboard::model::location::Location;
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard, journal,
    model::events::{Action, Event, EventKind, Hook, Snapshot},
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

fn hook_from(pid: Option<i32>, writer: &str, session: &str, action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: pid.map(key).map(Into::into),
            session: session.into(),
            writer: writer.into(),
            correlation: None,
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

fn hook(pid: i32, session: &str, action: Action, at: i64) -> Event {
    hook_from(Some(pid), "", session, action, at)
}

fn link(pid: i32, session: &str, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::SessionStart {
            key: key(pid).into(),
            session: session.into(),
        },
    }
}

fn snapshot(pid: i32, session: &str, previous: Option<&str>, since: i64, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::SessionSnapshot(Snapshot {
            key: key(pid).into(),
            session: session.into(),
            previous: previous.map(Into::into),
            since,
            status: Status::Idle,
            user_input: false,
        }),
    }
}

fn session(board: &Switchboard, pid: i32) -> Option<String> {
    agent(board, pid).session.clone()
}

fn agent(board: &Switchboard, pid: i32) -> &switchboard::model::agents::Agent {
    board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == pid))
        .unwrap()
}

fn holder(board: &Switchboard, session: &str) -> Option<i32> {
    board.holder(session).map(|k| match k {
        AgentKey::Process(k) => k.pid,
        AgentKey::Reported { .. } => unreachable!(),
    })
}

fn board(agents: &[(i32, Harness)]) -> Switchboard {
    let mut board = Switchboard::new();
    for (pid, harness) in agents {
        board.apply(detect(*pid, *harness));
    }
    board
}

#[test]
fn should_take_the_snapshot_session_when_the_snapshot_is_newer_than_the_agents_last_hook() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(snapshot(42, "s2", Some("s1"), 20, 25));
    assert_eq!(session(&board, 42).as_deref(), Some("s2"));
    assert_eq!(agent(&board, 42).previous.len(), 1);
}

#[test]
fn should_keep_the_hook_session_when_a_snapshot_for_another_session_is_older_than_the_binding() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(hook(42, "s1", Action::SessionStart, 20));
    board.apply(snapshot(42, "s2", Some("s1"), 10, 30));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
}

#[test]
fn should_keep_the_hook_session_when_a_hook_arrived_after_the_time_of_a_snapshot_for_another_session()
 {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(hook(42, "s1", Action::RunEnd, 30));
    board.apply(snapshot(42, "s2", Some("s1"), 20, 35));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
}

#[test]
fn should_hold_the_session_when_a_snapshot_names_the_session_already_held_after_a_later_hook() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(hook(42, "s1", Action::RunEnd, 30));
    board.apply(snapshot(42, "s1", Some("s1"), 20, 35));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
    assert_eq!(holder(&board, "s1"), Some(42));
    assert!(agent(&board, 42).previous.is_empty());
}

#[test]
fn should_ignore_a_snapshot_when_its_previous_session_is_not_the_agents_session() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(snapshot(42, "s2", None, 20, 25));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
}

#[test]
fn should_ignore_a_snapshot_when_it_claims_a_time_before_the_agent_was_seen() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(snapshot(42, "s1", None, 0, 25));
    assert_eq!(session(&board, 42), None);
}

#[test]
fn should_ignore_a_snapshot_when_it_claims_a_time_after_it_was_taken() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(snapshot(42, "s1", None, 30, 25));
    assert_eq!(session(&board, 42), None);
}

#[test]
fn should_ignore_a_snapshot_when_its_status_is_not_working_idle_or_permission() {
    let mut board = board(&[(42, Harness::Codex)]);
    let mut event = snapshot(42, "s1", None, 20, 25);
    if let EventKind::SessionSnapshot(s) = &mut event.kind {
        s.status = Status::Limited;
    }
    board.apply(event);
    assert_eq!(session(&board, 42), None);
}

#[test]
fn should_let_a_snapshot_take_the_session_when_a_session_start_hook_carries_the_same_time() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(hook(42, "s1", Action::SessionStart, 20));
    board.apply(snapshot(42, "s2", Some("s1"), 20, 25));
    assert_eq!(session(&board, 42).as_deref(), Some("s2"));
}

#[test]
fn should_let_a_session_start_hook_take_the_session_when_a_snapshot_carries_the_same_time() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(snapshot(42, "s2", None, 20, 25));
    board.apply(hook(42, "s1", Action::SessionStart, 20));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
}

#[test]
fn should_refuse_a_run_start_hook_for_another_session_when_a_snapshot_carries_the_same_time() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(snapshot(42, "s2", None, 20, 25));
    board.apply(hook(42, "s1", Action::RunStart, 20));
    assert_eq!(session(&board, 42).as_deref(), Some("s2"));
}

#[test]
fn should_rebind_to_a_newer_run_start_hook_when_the_session_came_from_a_link() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(link(42, "s1", 20));
    board.apply(hook(42, "s2", Action::RunStart, 30));
    assert_eq!(session(&board, 42).as_deref(), Some("s2"));
    assert_eq!(agent(&board, 42).previous.len(), 1);
}

#[test]
fn should_keep_the_hook_session_when_a_link_older_than_the_binding_arrives() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(hook(42, "s1", Action::RunStart, 30));
    board.apply(link(42, "s2", 20));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
}

#[test]
fn should_take_the_link_session_when_a_hook_binding_carries_the_same_time() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(hook(42, "s1", Action::RunStart, 30));
    board.apply(link(42, "s2", 30));
    assert_eq!(session(&board, 42).as_deref(), Some("s2"));
}

#[test]
fn should_take_the_link_session_when_the_agent_holds_none() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(link(42, "s1", 5));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
    assert_eq!(holder(&board, "s1"), Some(42));
}

#[test]
fn should_do_nothing_when_a_link_names_the_session_the_agent_already_holds() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(link(42, "s1", 5));
    assert!(!board.apply(link(42, "s1", 9)));
}

#[test]
fn should_ignore_a_link_when_its_agent_has_ended() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(Event {
        at: 5,
        kind: EventKind::ProcessDeath(key(42)),
    });
    assert!(!board.apply(link(42, "s1", 9)));
    assert_eq!(holder(&board, "s1"), None);
}

#[test]
fn should_refuse_a_session_start_hook_when_it_is_older_than_the_agents_binding() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(hook(42, "s1", Action::RunStart, 30));
    assert!(!board.apply(hook(42, "s2", Action::SessionStart, 20)));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
}

#[test]
fn should_not_rebind_when_a_run_start_hook_comes_from_a_subagent_writer() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(hook_from(Some(42), "sub", "s2", Action::RunStart, 40));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
}

#[test]
fn should_not_rebind_when_a_closing_hook_names_another_session_for_a_harness_that_binds_on_any_hook()
 {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(hook(42, "s2", Action::RunEnd, 40));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
}

#[test]
fn should_not_rebind_when_a_run_start_hook_is_not_after_the_binding() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(hook(42, "s2", Action::RunStart, 10));
    assert_eq!(session(&board, 42).as_deref(), Some("s1"));
}

#[test]
fn should_route_a_hook_naming_only_a_session_to_the_agent_that_holds_it() {
    let mut board = board(&[(42, Harness::Codex), (43, Harness::Codex)]);
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(hook_from(None, "", "s1", Action::AttentionRaise, 20));
    let open = agent(&board, 42)
        .spans
        .attention
        .iter()
        .filter(|s| s.end.is_none())
        .count();
    assert_eq!(open, 1);
    assert_eq!(agent(&board, 43).spans.attention.len(), 0);
}

#[test]
fn should_give_a_session_to_the_agent_with_the_newer_evidence_when_two_agents_claim_it() {
    let mut board = board(&[(42, Harness::Claude), (43, Harness::Claude)]);
    board.apply(hook(42, "s", Action::RunStart, 10));
    board.apply(hook(43, "s", Action::SessionStart, 20));
    assert_eq!(holder(&board, "s"), Some(43));
    assert_eq!(session(&board, 42), None);
    assert_eq!(session(&board, 43).as_deref(), Some("s"));
}

#[test]
fn should_keep_the_session_with_its_holder_when_another_agent_claims_it_with_older_evidence() {
    let mut board = board(&[(42, Harness::Claude), (43, Harness::Claude)]);
    board.apply(hook(42, "s", Action::RunStart, 10));
    board.apply(hook(43, "s", Action::SessionStart, 5));
    assert_eq!(holder(&board, "s"), Some(42));
    assert_eq!(session(&board, 43), None);
}

#[test]
fn should_give_a_session_to_the_later_claimant_when_two_agents_claim_it_at_the_same_time() {
    let mut board = board(&[(42, Harness::Claude), (43, Harness::Claude)]);
    board.apply(hook(42, "s", Action::RunStart, 10));
    board.apply(hook(43, "s", Action::SessionStart, 10));
    assert_eq!(holder(&board, "s"), Some(43));
    assert_eq!(session(&board, 42), None);
}

#[test]
fn should_give_a_session_to_a_link_claimant_when_it_is_newer_than_the_holders_binding() {
    let mut board = board(&[(42, Harness::Claude), (43, Harness::Claude)]);
    board.apply(hook(42, "s", Action::RunStart, 10));
    board.apply(link(43, "s", 20));
    assert_eq!(holder(&board, "s"), Some(43));
}

#[test]
fn should_keep_the_loser_spans_as_a_finished_episode_when_a_session_moves() {
    let mut board = board(&[(42, Harness::Claude), (43, Harness::Claude)]);
    board.apply(hook(42, "s", Action::RunStart, 10));
    board.apply(hook(43, "s", Action::SessionStart, 20));
    let loser = agent(&board, 42);
    assert_eq!(loser.previous.len(), 1);
    let (name, spans) = &loser.previous[0];
    assert_eq!(name, "s");
    assert_eq!(
        spans.activity.iter().map(|s| s.start).collect::<Vec<_>>(),
        vec![10]
    );
    assert!(spans.activity.iter().all(|s| s.end.is_some()));
    assert!(loser.spans.activity.is_empty());
    assert_eq!(loser.session_started_at, 20);
}

#[test]
fn should_keep_the_agents_previous_session_as_an_episode_when_it_binds_another() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(link(42, "s2", 20));
    let a = agent(&board, 42);
    assert_eq!(a.previous.len(), 1);
    assert_eq!(a.previous[0].0, "s1");
    assert_eq!(holder(&board, "s1"), None);
    assert_eq!(holder(&board, "s2"), Some(42));
}

#[test]
fn should_take_a_session_from_its_holder_when_a_snapshot_is_newer_than_the_holders_evidence() {
    let mut board = board(&[(42, Harness::Codex), (43, Harness::Codex)]);
    board.apply(hook(42, "s", Action::RunStart, 10));
    board.apply(snapshot(43, "s", None, 20, 25));
    assert_eq!(holder(&board, "s"), Some(43));
    assert_eq!(session(&board, 42), None);
}

#[test]
fn should_leave_the_session_with_its_holder_when_a_snapshot_is_older_than_the_holders_binding() {
    let mut board = board(&[(42, Harness::Codex), (43, Harness::Codex)]);
    board.apply(hook(42, "s", Action::RunStart, 30));
    board.apply(snapshot(43, "s", None, 20, 35));
    assert_eq!(holder(&board, "s"), Some(42));
    assert_eq!(session(&board, 43), None);
}

#[test]
fn should_leave_the_session_with_its_holder_when_the_holder_had_a_hook_after_the_snapshot_time() {
    let mut board = board(&[(42, Harness::Codex), (43, Harness::Codex)]);
    board.apply(hook(42, "s", Action::RunStart, 10));
    board.apply(hook(42, "s", Action::RunEnd, 30));
    board.apply(snapshot(43, "s", None, 20, 35));
    assert_eq!(holder(&board, "s"), Some(42));
    assert_eq!(session(&board, 43), None);
}

#[test]
fn should_file_a_takeover_under_the_losing_agent_when_a_snapshot_rebinds_its_session() {
    let mut board = board(&[(42, Harness::Codex), (43, Harness::Codex)]);
    let mut entries = Vec::new();
    journal::apply(
        &mut board,
        hook(42, "s", Action::RunStart, 10),
        &mut entries,
    );
    journal::apply(&mut board, snapshot(43, "s", None, 20, 25), &mut entries);
    let victim: AgentKey = key(42).into();
    let taker: AgentKey = key(43).into();
    let filed: Vec<_> = entries
        .iter()
        .filter(|(owner, event)| {
            *owner == Some(victim)
                && matches!(&event.kind, EventKind::SessionStart { key, session } if *key == taker && session == "s")
        })
        .collect();
    assert_eq!(filed.len(), 1);
}

#[test]
fn should_bind_when_a_snapshot_for_a_session_held_by_the_same_agent_replays_buffered_hooks() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(hook_from(None, "", "s", Action::RunStart, 12));
    board.apply(snapshot(42, "s", None, 10, 20));
    assert_eq!(holder(&board, "s"), Some(42));
}

fn claims(tty: i32, status: Status, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::StatusClaims(switchboard::model::events::StatusClaims {
            source: "herdr",
            claims: [(Location::Tty(tty), status)].into(),
        }),
    }
}

fn claim_spans(board: &Switchboard, pid: i32) -> Vec<(i64, Option<i64>)> {
    agent(board, pid)
        .spans
        .claimed
        .iter()
        .map(|s| (s.start, s.end))
        .collect()
}

#[test]
fn should_start_the_claim_span_at_the_snapshot_since_when_a_snapshot_rebinds_the_session() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(claims(42, Status::Idle, 5));
    board.apply(hook(42, "s1", Action::RunStart, 10));
    board.apply(snapshot(42, "s2", Some("s1"), 20, 25));
    assert_eq!(claim_spans(&board, 42), vec![(20, None)]);
}

#[test]
fn should_start_the_claim_span_at_the_hook_time_when_a_hook_rebinds_the_session() {
    let mut board = board(&[(42, Harness::Codex)]);
    board.apply(claims(42, Status::Idle, 5));
    board.apply(hook(42, "s1", Action::SessionStart, 10));
    board.apply(hook(42, "s2", Action::SessionStart, 20));
    assert_eq!(claim_spans(&board, 42), vec![(20, None)]);
}

#[test]
fn should_reopen_the_claim_span_after_the_close_when_a_closing_hook_binds_a_claude_session() {
    let mut board = board(&[(42, Harness::Claude)]);
    board.apply(claims(42, Status::Idle, 5));
    board.apply(hook(42, "s1", Action::SessionEnd, 10));
    assert_eq!(claim_spans(&board, 42), vec![(5, Some(10)), (10, None)]);
}
