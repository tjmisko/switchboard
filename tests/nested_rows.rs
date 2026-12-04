mod common;

use serde_json::{Value, json};
use switchboard::{
    Harness, Process, Switchboard,
    model::agents::AgentKey,
    model::events::{Action, Event, EventKind, Hook},
    model::live::LiveView,
    present::{self, Feed, Projects},
    process::{ProcessKey, snapshot_using},
    sys::{ProcState, Stat},
    view::nest_lanes,
    wire,
};

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 7,
        boot: 1,
    }
}

fn process(pid: i32, tty: i32, parent: Option<ProcessKey>) -> Process {
    Process {
        pid,
        ppid: 1,
        tty,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: ProcState::Sleeping,
        starttime: 7,
        boot: 1,
        parent,
    }
}

fn detect(p: Process, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::ProcessDetect(p),
    }
}

fn hook(pid: i32, session: &str, action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key(pid).into()),
            session: session.into(),
            writer: String::new(),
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

fn board_with_nested() -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(detect(process(10, 34816, None), 1));
    board.apply(detect(process(20, 0, Some(key(10))), 2));
    board
}

fn agent(board: &Switchboard, pid: i32) -> &switchboard::model::agents::Agent {
    board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == pid))
        .unwrap()
}

#[test]
fn should_round_trip_the_parent_key_through_the_wire() {
    common::default_config();
    let event = detect(process(20, 0, Some(key(10))), 5);
    let back = wire::decode(&wire::encode(&event).unwrap()).unwrap();
    let EventKind::ProcessDetect(p) = back.kind else {
        panic!("not a detect")
    };
    assert_eq!(p.parent, Some(key(10)));
}

#[test]
fn should_decode_a_record_with_no_parent_as_none() {
    common::default_config();
    let event = detect(process(20, 34816, None), 5);
    let back = wire::decode(&wire::encode(&event).unwrap()).unwrap();
    let EventKind::ProcessDetect(p) = back.kind else {
        panic!("not a detect")
    };
    assert_eq!(p.parent, None);
}

#[test]
fn should_give_a_nested_row_no_location_when_it_has_no_tty() {
    let board = board_with_nested();
    assert!(agent(&board, 10).location.is_some());
    assert!(agent(&board, 20).location.is_none());
}

fn fake_stat(pid: i32, ppid: i32, tty: i32, comm: &str) -> Stat {
    Stat {
        pid,
        ppid,
        tty,
        starttime: 7,
        state: ProcState::Sleeping,
        comm: comm.into(),
    }
}

fn chain() -> impl Fn(i32) -> Option<Stat> {
    let stats = [
        fake_stat(10, 1, 34816, "claude"),
        fake_stat(15, 10, 0, "bash"),
        fake_stat(20, 15, 0, "claude"),
    ];
    move |pid| stats.iter().find(|s| s.pid == pid).cloned()
}

fn inner_key() -> ProcessKey {
    ProcessKey {
        pid: 20,
        starttime: 7,
        boot: switchboard::process::boot_id(),
    }
}

#[test]
fn should_snapshot_a_tty_less_harness_when_an_ancestor_is_a_harness() {
    common::default_config();
    let found = snapshot_using(inner_key(), &[], chain(), |_| None).unwrap();
    assert_eq!(found.tty, 0);
    assert_eq!(found.parent.map(|p| p.pid), Some(10));
}

#[test]
fn should_not_snapshot_a_tty_less_harness_when_no_ancestor_is_a_harness() {
    common::default_config();
    let stats = [fake_stat(15, 1, 0, "bash"), fake_stat(20, 15, 0, "claude")];
    let lookup = move |pid: i32| stats.iter().find(|s| s.pid == pid).cloned();
    assert!(snapshot_using(inner_key(), &[], lookup, |_| None).is_none());
}

#[test]
fn should_not_snapshot_a_nested_codex_exec() {
    common::default_config();
    let stats = [
        fake_stat(10, 1, 34816, "claude"),
        fake_stat(15, 10, 0, "bash"),
        fake_stat(20, 15, 0, "codex"),
    ];
    let lookup = move |pid: i32| stats.iter().find(|s| s.pid == pid).cloned();
    let exec = |_: i32| {
        Some(vec![
            "codex".to_string(),
            "exec".to_string(),
            "x".to_string(),
        ])
    };
    assert!(snapshot_using(inner_key(), &[], lookup, exec).is_none());
}

#[test]
fn should_bind_a_parked_hook_once_the_nested_row_exists() {
    common::default_config();
    let mut board = Switchboard::new();
    board.apply(detect(process(10, 34816, None), 1));
    let found = snapshot_using(inner_key(), &[], chain(), |_| None).unwrap();
    assert_eq!(found.process_key(), inner_key());
    let mut hook = hook(20, "inner", Action::RunStart, 6);
    if let EventKind::Hook(h) = &mut hook.kind {
        h.key = Some(inner_key().into());
    }
    board.apply(detect(found, 5));
    board.apply(hook);
    let row = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 20))
        .unwrap();
    assert_eq!(row.session.as_deref(), Some("inner"));
    assert_eq!(agent(&board, 10).session, None);
}

#[test]
fn should_bind_a_hook_directly_when_the_nested_row_already_exists() {
    let mut board = board_with_nested();
    board.apply(hook(20, "inner", Action::RunStart, 6));
    assert_eq!(agent(&board, 20).session.as_deref(), Some("inner"));
    assert_eq!(agent(&board, 10).session, None);
}

#[test]
fn should_keep_the_nested_row_and_its_parent_key_when_the_outer_process_dies() {
    let mut board = board_with_nested();
    board.apply(Event {
        at: 9,
        kind: EventKind::ProcessDeath(key(10)),
    });
    assert!(agent(&board, 10).ended_at.is_some());
    let inner = agent(&board, 20);
    assert!(inner.ended_at.is_none());
    assert_eq!(inner.process().unwrap().parent, Some(key(10)));
    let view = LiveView::new(&board, 1, 10);
    assert_eq!(view.targets.len(), 1);
    assert_eq!(view.targets[0].parent, Some(key(10)));
}

#[test]
fn should_end_only_the_nested_row_when_the_nested_process_dies() {
    let mut board = board_with_nested();
    board.apply(Event {
        at: 9,
        kind: EventKind::ProcessDeath(key(20)),
    });
    assert!(agent(&board, 20).ended_at.is_some());
    assert!(agent(&board, 10).ended_at.is_none());
}

#[test]
fn should_expose_parent_in_live_json_when_the_row_is_nested() {
    let board = board_with_nested();
    let json = LiveView::new(&board, 1, 10).json();
    assert_eq!(json["v"], 2);
    let rows = json["targets"].as_array().unwrap();
    let inner = rows.iter().find(|r| r["pid"] == 20).unwrap();
    let outer = rows.iter().find(|r| r["pid"] == 10).unwrap();
    assert_eq!(inner["parent"]["pid"], 10);
    assert_eq!(inner["parent"]["starttime"], 7);
    assert_eq!(inner["parent"]["boot"], format!("{:032x}", 1));
    assert!(outer["parent"].is_null());
    assert_eq!(inner["navigable"], false);
}

#[test]
fn should_skip_a_nested_row_with_no_location_in_nav() {
    let board = board_with_nested();
    let view = LiveView::new(&board, 1, 10);
    let outer = AgentKey::Process(key(10));
    let inner = AgentKey::Process(key(20));
    for command in ["next", "prev", "cycle", "attention"] {
        assert_ne!(
            switchboard::nav::choose(&view, Some(outer), command),
            Some(inner),
            "{command}"
        );
        assert_ne!(
            switchboard::nav::choose(&view, None, command),
            Some(inner),
            "{command}"
        );
    }
}

#[test]
fn should_never_pick_a_nested_row_when_it_is_the_only_one_asking_for_attention() {
    let mut board = Switchboard::new();
    board.apply(detect(process(20, 0, Some(key(10))), 2));
    board.apply(hook(20, "inner", Action::AttentionRaise, 3));
    let view = LiveView::new(&board, 1, 10);
    assert_eq!(switchboard::nav::choose(&view, None, "attention"), None);
}

#[test]
fn should_skip_a_nested_row_in_waybar_slots() {
    common::default_config();
    let board = board_with_nested();
    let json = LiveView::new(&board, 1, 10).json();
    let cells = present::cells(&Feed::from_json(&json), &Projects::default(), 0);
    assert_eq!(cells.len(), 1);
    assert_eq!(cells[0].pid, Some(10));
    let slots = switchboard::bar::format::waybar::slots(&cells, 100_000.);
    let shown = slots
        .iter()
        .filter(|s| serde_json::from_str::<Value>(s).unwrap()["class"] != json!(["empty"]))
        .count();
    assert_eq!(shown, 1);
}

fn lane(pid: i64, parent: Option<i64>) -> Value {
    let mut lane = json!({"pid": pid, "starttime": 7});
    if let Some(parent) = parent {
        lane["parent"] = json!({"pid": parent, "starttime": 7});
    }
    lane
}

fn order(lanes: Vec<Value>) -> Vec<i64> {
    nest_lanes(lanes)
        .iter()
        .map(|l| l["pid"].as_i64().unwrap())
        .collect()
}

#[test]
fn should_sort_a_nested_lane_under_its_parent_when_other_lanes_sit_between() {
    assert_eq!(
        order(vec![lane(1, None), lane(2, None), lane(3, Some(1))]),
        [1, 3, 2]
    );
}

#[test]
fn should_sort_two_levels_of_nesting_under_each_parent() {
    assert_eq!(
        order(vec![
            lane(1, None),
            lane(2, None),
            lane(4, Some(3)),
            lane(3, Some(1))
        ]),
        [1, 3, 4, 2]
    );
}

#[test]
fn should_keep_a_lane_in_place_when_its_parent_has_no_lane() {
    assert_eq!(
        order(vec![lane(1, None), lane(2, Some(99)), lane(3, None)]),
        [1, 2, 3]
    );
}

#[test]
fn should_keep_every_lane_when_parents_form_a_cycle() {
    let mut got = order(vec![lane(1, Some(2)), lane(2, Some(1))]);
    got.sort();
    assert_eq!(got, [1, 2]);
}

#[test]
fn should_place_a_nested_lane_after_the_last_lane_of_a_parent_that_changed_sessions() {
    assert_eq!(
        order(vec![
            lane(1, None),
            lane(3, Some(1)),
            lane(1, None),
            lane(2, None)
        ]),
        [1, 1, 3, 2]
    );
}

fn session_row<'a>(
    settled: &'a switchboard::settled::Settled,
    session: &str,
) -> &'a switchboard::settled::SessionRow {
    settled
        .sessions
        .iter()
        .find(|row| row.session == session)
        .unwrap()
}

#[test]
fn should_record_the_outer_session_as_parent_session_when_a_nested_row_binds() {
    let mut board = board_with_nested();
    board.apply(hook(10, "outer", Action::SessionStart, 10));
    board.apply(hook(20, "inner", Action::SessionStart, 20));
    let settled = board.take_settled();
    let inner = session_row(&settled, "inner");
    assert_eq!(inner.parent_session.as_deref(), Some("outer"));
    assert_eq!(inner.parent_kind.as_deref(), Some("nested"));
    assert_eq!(session_row(&settled, "outer").parent_session, None);
    let agent_row = settled
        .agents
        .iter()
        .find(|a| a.key == AgentKey::Process(key(20)))
        .unwrap();
    assert_eq!(agent_row.parent, Some(AgentKey::Process(key(10))));
}

#[test]
fn should_leave_parent_session_empty_when_the_outer_process_holds_no_session() {
    let mut board = board_with_nested();
    board.apply(hook(20, "inner", Action::SessionStart, 20));
    let settled = board.take_settled();
    assert_eq!(session_row(&settled, "inner").parent_session, None);
}
