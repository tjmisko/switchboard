use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Event, EventKind, Place},
    model::live::{LiveView, Target},
    model::location::Location,
    model::status::Status,
    nav::{choose, holds_location},
    process::{ProcessKey, key_for_pid},
};

fn process(pid: i32, tty: i32) -> Process {
    Process {
        pid,
        ppid: 1,
        tty,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Running,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

fn board_with(processes: &[Process]) -> Switchboard {
    let mut board = Switchboard::new();
    for (at, p) in processes.iter().enumerate() {
        board.apply(Event {
            at: at as i64,
            kind: EventKind::ProcessDetect(p.clone()),
        });
    }
    board
}

fn target(pid: i32, location: Option<Location>) -> Target {
    Target {
        key: ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        }
        .into(),
        location,
        title: String::new(),
        project: String::new(),
        session: None,
        observed_at: 0,
        status: Status::Idle,
        suspended: false,
        status_since: 0,
        harness: Harness::Claude,
        cwd: None,
        children: 0,
        children_seen: 0,
        place: None,
        provider: None,
        model: None,
        subagents: Vec::new(),
        waiting_on: Vec::new(),
        services: Vec::new(),
        parent: None,
    }
}

fn view(targets: Vec<Target>) -> LiveView {
    LiveView {
        version: 1,
        generated_at: 0,
        targets,
        omitted: 0,
    }
}

#[test]
fn should_mark_a_session_navigable_when_it_has_a_location() {
    assert!(target(1, Some(Location::Tty(5))).navigable());
    assert!(!target(1, None).navigable());
}

#[test]
fn should_derive_a_tty_location_when_the_process_has_a_tty() {
    let board = board_with(&[process(1, 7), process(2, 0)]);
    let locations: Vec<_> = board.agents().map(|a| a.location).collect();
    assert_eq!(locations, [Some(Location::Tty(7)), None]);
}

#[test]
fn should_leave_a_session_out_of_next_prev_and_attention_when_it_has_no_location() {
    let rows = view(vec![
        target(1, Some(Location::Tty(1))),
        target(2, None),
        target(3, Some(Location::Tty(3))),
    ]);
    let pid =
        |key: Option<switchboard::model::agents::AgentKey>| key.map(|k| k.process().unwrap().pid);
    for command in ["next", "prev", "attention"] {
        let mut visited = Vec::new();
        let mut selected = None;
        for _ in 0..4 {
            selected = choose(&rows, selected, command);
            visited.push(pid(selected));
        }
        assert!(!visited.contains(&Some(2)), "{command}: {visited:?}");
    }
}

#[test]
fn should_give_a_session_its_place_when_a_placement_arrives_for_its_location() {
    let mut board = board_with(&[process(1, 7), process(2, 8)]);
    let place = Place {
        workspace: 3,
        x: 0,
        y: 0,
        tab: 0,
        col: 0,
        row: 0,
    };
    board.apply(Event {
        at: 10,
        kind: EventKind::Placement([(Location::Tty(7), place)].into()),
    });
    let live = LiveView::new(&board, 1, 10);
    let placed = |pid| {
        live.targets
            .iter()
            .find(|t| t.key.process().is_some_and(|k| k.pid == pid))
            .unwrap()
            .place
    };
    assert_eq!(placed(1), Some(place));
    assert_eq!(placed(2), None);
}

#[test]
fn should_write_tty_0_and_navigable_false_to_live_json_when_a_session_has_no_location() {
    let board = board_with(&[process(1, 0), process(2, 9)]);
    let json = LiveView::new(&board, 1, 10).json();
    let rows = json["targets"].as_array().unwrap();
    let row = |pid| rows.iter().find(|r| r["pid"] == pid).unwrap();
    assert_eq!(row(1)["tty"], 0);
    assert_eq!(row(1)["navigable"], false);
    assert_eq!(row(2)["tty"], 9);
    assert_eq!(row(2)["navigable"], true);
}

#[test]
fn should_refuse_a_focus_when_the_process_no_longer_holds_the_tty_it_was_routed_by() {
    let key = key_for_pid(std::process::id() as i32).unwrap();
    let held = switchboard::sys::stat(key.pid).unwrap().unwrap().tty;
    assert!(holds_location(key.into(), Location::Tty(held)));
    assert!(!holds_location(key.into(), Location::Tty(held + 1)));
}

#[test]
fn should_refuse_a_focus_when_the_process_lifetime_differs() {
    let key = key_for_pid(std::process::id() as i32).unwrap();
    let held = switchboard::sys::stat(key.pid).unwrap().unwrap().tty;
    let reused = ProcessKey {
        starttime: key.starttime + 1,
        ..key
    };
    assert!(!holds_location(reused.into(), Location::Tty(held)));
}
