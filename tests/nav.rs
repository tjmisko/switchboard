use serde_json::json;
use switchboard::{
    nav::{publish_refresh, route_for_address, route_for_command},
    route::{Route, join},
    terminal::parse_wezterm_panes,
    wm::parse_hyprland_windows,
};

fn joined(
    panes: serde_json::Value,
    clients: serde_json::Value,
    gui: Option<i64>,
    socket: Option<&str>,
    focused_pane: Option<u64>,
) -> std::collections::HashMap<switchboard::model::location::Location, Route> {
    join(
        &parse_wezterm_panes(&panes, gui, socket.map(std::path::Path::new), focused_pane),
        &parse_hyprland_windows(&clients),
    )
}

#[test]
fn duplicate_window_numbers_require_the_gui_identity() {
    let panes = json!([{"tty_name":"/dev/null", "pane_id":0, "window_id":0}]);
    let clients = json!([
        {"pid":100, "mapped":true, "title":"terminal [sbw:100:0]", "address":"0x100"},
        {"pid":200, "mapped":true, "title":"terminal [sbw:200:0]", "address":"0x200"}
    ]);
    assert!(joined(panes.clone(), clients.clone(), None, None, None).is_empty());
    let routes = joined(panes, clients, Some(100), Some("/tmp/gui-sock-100"), None);
    assert_eq!(routes.len(), 1);
    let route = routes.values().next().unwrap();
    assert_eq!(route.window.address, "0x100");
    assert!(matches!(
        &route.pane().handle,
        switchboard::terminal::PaneHandle::WezTerm { socket: Some(s), .. }
            if s == std::path::Path::new("/tmp/gui-sock-100")
    ));
}

#[test]
fn waybar_selectors_reject_a_different_boot() {
    use switchboard::{
        Harness, Process, Switchboard,
        model::events::{Event, EventKind},
        model::live::LiveView,
        nav::choose,
    };
    let mut board = Switchboard::new();
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 100,
        boot: 1,
        parent: None,
    };
    let key = process.process_key();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process),
    });
    let view = LiveView::new(&board, 1, 1);
    assert_eq!(
        choose(
            &view,
            None,
            "focus boot:00000000000000000000000000000001:pid:42:start:100"
        ),
        Some(key.into())
    );
    assert_eq!(
        choose(
            &view,
            None,
            "focus boot:00000000000000000000000000000002:pid:42:start:100"
        ),
        None
    );
}

#[test]
fn should_read_workspace_and_pane_position_when_the_window_is_resolved() {
    let panes = json!([{"tty_name":"/dev/null", "pane_id":3, "window_id":0, "tab_id":2, "left_col":68, "top_row":0}]);
    let clients = json!([{"pid":100, "mapped":true, "title":"t [sbw:100:0]", "address":"0x1",
        "workspace":{"id":4, "name":"4"}, "at":[8, 38]}]);
    let route = joined(panes, clients, None, None, None)
        .into_values()
        .next()
        .unwrap();
    let place = route.place().unwrap();
    assert_eq!((place.workspace, place.x, place.y), (4, 8, 38));
    assert_eq!((place.tab, place.col, place.row), (2, 68, 0));
}

#[test]
fn should_leave_place_unknown_when_hyprland_omits_the_workspace() {
    let panes = json!([{"tty_name":"/dev/null", "pane_id":3, "window_id":0}]);
    for client in [
        json!({"pid":100, "mapped":true, "title":"t [sbw:100:0]", "address":"0x1", "at":[0, 0]}),
        json!({"pid":100, "mapped":true, "title":"t [sbw:100:0]", "address":"0x1", "workspace":{"id":0}, "at":[0, 0]}),
        json!({"pid":100, "mapped":true, "title":"t [sbw:100:0]", "address":"0x1", "workspace":{"id":"4"}, "at":[0, 0]}),
    ] {
        let route = joined(panes.clone(), json!([client]), None, None, None)
            .into_values()
            .next()
            .unwrap();
        assert!(route.place().is_none());
    }
}

fn two_tabs_in_one_window(
    focused_pane: Option<u64>,
    active_window: bool,
) -> std::collections::HashMap<switchboard::model::location::Location, Route> {
    let panes = json!([
        {"tty_name":"/dev/null", "pane_id":3, "window_id":1, "tab_id":3, "is_active":true},
        {"tty_name":"/dev/zero", "pane_id":4, "window_id":1, "tab_id":4, "is_active":true}
    ]);
    let clients = json!([{"pid":100, "mapped":true, "title":"t [sbw:100:1]", "address":"0x1",
        "focusHistoryID": if active_window { 0 } else { 1 }}]);
    joined(panes, clients, Some(100), None, focused_pane)
}

fn focused_ttys(
    routes: &std::collections::HashMap<switchboard::model::location::Location, Route>,
) -> Vec<switchboard::model::location::Location> {
    routes
        .iter()
        .filter(|(_, r)| r.focused())
        .map(|(tty, _)| *tty)
        .collect()
}

#[test]
fn should_pick_the_gui_focused_pane_when_tabs_share_a_window() {
    for _ in 0..50 {
        let routes = two_tabs_in_one_window(Some(4), true);
        assert_eq!(routes.len(), 2);
        let expected = routes
            .iter()
            .find(|(_, r)| r.pane().title.is_empty() && r.pane().tab == 4)
            .map(|(tty, _)| *tty)
            .unwrap();
        assert_eq!(focused_ttys(&routes), vec![expected]);
    }
}

#[test]
fn should_report_two_focused_routes_when_the_fallback_is_ambiguous() {
    let routes = two_tabs_in_one_window(None, true);
    assert_eq!(focused_ttys(&routes).len(), 2);
}

#[test]
fn should_report_no_focus_when_another_window_is_active() {
    let routes = two_tabs_in_one_window(Some(4), false);
    assert_eq!(routes.len(), 2);
    assert!(focused_ttys(&routes).is_empty());
}

#[test]
fn should_parse_pane_state_when_the_command_is_well_formed() {
    use switchboard::nav::{PaneState, parse_pane_state};
    assert_eq!(
        parse_pane_state("pane-state 4321 9 3 true"),
        Some(PaneState {
            gui: 4321,
            window: 9,
            pane: 3,
            focused: true,
            seen_ms: None,
        })
    );
    assert_eq!(
        parse_pane_state("pane-state 4321 9 3 false").map(|s| s.focused),
        Some(false)
    );
}

#[test]
fn should_parse_seen_ms_when_pane_state_carries_a_fifth_word() {
    use switchboard::nav::parse_pane_state;
    assert_eq!(
        parse_pane_state("pane-state 4321 9 3 true 1700000000250").and_then(|s| s.seen_ms),
        Some(1_700_000_000_250)
    );
}

#[test]
fn should_reject_pane_state_when_seen_ms_is_not_a_plain_number() {
    use switchboard::nav::parse_pane_state;
    for bad in [
        "pane-state 1 2 3 true -5",
        "pane-state 1 2 3 true +5",
        "pane-state 1 2 3 true 1.5",
        "pane-state 1 2 3 true 1e3",
        "pane-state 1 2 3 true ",
        "pane-state 1 2 3 true 5 6",
        "pane-state 1 2 3 true 99999999999999999999",
    ] {
        assert_eq!(parse_pane_state(bad), None, "{bad}");
    }
}

#[test]
fn should_count_a_pane_switch_when_the_focused_pane_of_a_window_changes() {
    use switchboard::nav::{PaneFocus, parse_pane_state};
    let mut focus = PaneFocus::default();
    let state = |text| parse_pane_state(text).unwrap();
    assert!(
        !focus.switched(&state("pane-state 1 2 3 true")),
        "first sight of a window"
    );
    assert!(focus.switched(&state("pane-state 1 2 4 true")));
    assert!(focus.switched(&state("pane-state 1 2 3 true 1700000000250")));
}

#[test]
fn should_not_count_a_pane_switch_when_a_window_regains_focus_with_the_same_pane() {
    use switchboard::nav::{PaneFocus, parse_pane_state};
    let mut focus = PaneFocus::default();
    let state = |text| parse_pane_state(text).unwrap();
    assert!(!focus.switched(&state("pane-state 1 2 3 true")));
    assert!(!focus.switched(&state("pane-state 1 2 3 false")));
    assert!(!focus.switched(&state("pane-state 1 2 3 true")));
}

#[test]
fn should_not_count_a_pane_switch_when_focus_moves_to_another_window() {
    use switchboard::nav::{PaneFocus, parse_pane_state};
    let mut focus = PaneFocus::default();
    let state = |text| parse_pane_state(text).unwrap();
    assert!(!focus.switched(&state("pane-state 1 2 3 true")));
    assert!(!focus.switched(&state("pane-state 1 5 6 true")));
    assert!(
        !focus.switched(&state("pane-state 9 2 7 true")),
        "another GUI"
    );
    assert!(!focus.switched(&state("pane-state 1 2 3 true")));
    assert!(
        !focus.switched(&state("pane-state 1 2 8 false")),
        "an unfocused report"
    );
}

#[test]
fn should_reject_pane_state_when_the_command_is_malformed() {
    use switchboard::nav::parse_pane_state;
    for bad in [
        "pane-state",
        "pane-state 1 2 3",
        "pane-state 1 2 3 yes",
        "pane-state 1 2 3 true extra",
        "pane-state a 2 3 true",
        "pane-state -1 2 -3 true",
        "pane-state 1  2 3 true",
        "pane-state 1 2 3 TRUE",
        "pane-state 99999999999999999999 2 3 true",
        "focus 1 2 3 true",
    ] {
        assert_eq!(parse_pane_state(bad), None, "{bad}");
    }
}

#[test]
fn should_find_the_tty_when_pane_state_names_a_routed_pane() {
    use switchboard::nav::{PaneState, pane_tty};
    let panes = json!([{"tty_name":"/dev/null", "pane_id":3, "window_id":0}]);
    let clients = json!([{"pid":100, "mapped":true, "title":"t [sbw:100:0]", "address":"0x1"}]);
    let routes = joined(panes, clients, Some(100), None, None);
    let tty = *routes.keys().next().unwrap();
    let state = |gui, window, pane| PaneState {
        gui,
        window,
        pane,
        focused: true,
        seen_ms: None,
    };
    assert_eq!(pane_tty(&routes, &state(100, 0, 3)), Some(tty));
    assert_eq!(pane_tty(&routes, &state(200, 0, 3)), None);
    assert_eq!(pane_tty(&routes, &state(100, 1, 3)), None);
    assert_eq!(pane_tty(&routes, &state(100, 0, 4)), None);
}

fn two_window_routes(
    second_window_address: &str,
    focused_pane: Option<u64>,
) -> std::collections::HashMap<switchboard::model::location::Location, Route> {
    let panes = json!([
        {"tty_name":"/dev/null", "pane_id":3, "window_id":1},
        {"tty_name":"/dev/zero", "pane_id":4, "window_id":2}
    ]);
    let clients = json!([
        {"pid":100, "mapped":true, "title":"terminal [sbw:100:1]", "address":"0x100"},
        {"pid":100, "mapped":true, "title":"terminal [sbw:100:2]", "address":second_window_address}
    ]);
    joined(panes, clients, Some(100), None, focused_pane)
}

fn tty_of(
    routes: &std::collections::HashMap<switchboard::model::location::Location, Route>,
    address: &str,
) -> switchboard::model::location::Location {
    *routes
        .iter()
        .find(|(_, r)| r.window.address == address)
        .unwrap()
        .0
}

#[test]
fn should_select_the_session_in_a_focused_window_when_the_compositor_reports_its_address() {
    let routes = two_window_routes("0x200", None);
    let expected = tty_of(&routes, "0x200");
    assert_eq!(
        route_for_address(&routes, Some("0x200"), None),
        Some(expected)
    );
}

#[test]
fn should_leave_the_selection_unchanged_when_the_address_matches_no_route() {
    let routes = two_window_routes("0x200", None);
    let current = tty_of(&routes, "0x100");
    assert_eq!(
        route_for_address(&routes, Some("0x999"), Some(current)),
        Some(current)
    );
    assert_eq!(route_for_address(&routes, Some("0x999"), None), None);
}

#[test]
fn should_prefer_the_pane_last_known_focused_when_several_routes_share_a_window() {
    for focused in [3, 4] {
        let routes = two_window_routes("0x100", Some(focused));
        let expected = routes
            .iter()
            .find(|(_, r)| r.pane().focused)
            .map(|(tty, _)| *tty)
            .unwrap();
        assert_eq!(
            route_for_address(&routes, Some("0x100"), None),
            Some(expected)
        );
    }
}

#[test]
fn should_clear_the_selection_when_the_compositor_reports_no_active_window() {
    let routes = two_window_routes("0x200", None);
    let current = tty_of(&routes, "0x100");
    assert_eq!(route_for_address(&routes, None, Some(current)), None);
}

fn pending(address: &str, received: std::time::Instant) -> switchboard::nav::Pending {
    switchboard::nav::Pending::new(address.into(), 42, 1500, received)
}

#[test]
fn should_record_a_verified_sample_when_the_confirmation_arrives_before_the_deadline() {
    let start = std::time::Instant::now();
    let mut c = switchboard::nav::Confirmations::default();
    c.begin(pending("0x1", start), None, start);
    assert!(!c.confirm("0x2", start));
    assert!(c.confirm("0x1", start + std::time::Duration::from_millis(20)));
    assert_eq!(c.samples.len(), 1);
    assert_eq!(c.samples[0]["verified_us"], 20_000);
    assert_eq!(c.samples[0]["dispatch_us"], 1500);
    assert_eq!(c.failures, 0);
    assert!(c.deadline().is_none());
}

#[test]
fn should_count_a_failure_when_the_deadline_passes_without_confirmation() {
    let start = std::time::Instant::now();
    let mut c = switchboard::nav::Confirmations::default();
    c.begin(pending("0x1", start), None, start);
    assert!(
        c.expire(start + std::time::Duration::from_millis(499))
            .is_none()
    );
    let expired = c
        .expire(start + std::time::Duration::from_millis(500))
        .unwrap();
    assert_eq!(expired.address, "0x1");
    assert_eq!(c.failures, 1);
    assert!(c.samples[0]["verified_us"].is_null());
    assert!(!c.confirm("0x1", start + std::time::Duration::from_millis(600)));
}

#[test]
fn should_mark_a_pending_confirmation_superseded_when_a_new_command_arrives() {
    let start = std::time::Instant::now();
    let mut c = switchboard::nav::Confirmations::default();
    c.begin(pending("0x1", start), None, start);
    c.begin(pending("0x2", start), None, start);
    assert_eq!(c.superseded, 1);
    assert_eq!(c.failures, 0);
    assert!(c.samples[0]["verified_us"].is_null());
    assert!(!c.confirm("0x1", start));
    assert!(c.confirm("0x2", start));
    assert_eq!(c.samples.len(), 2);
}

#[test]
fn should_record_a_verified_sample_immediately_when_the_target_window_is_already_active() {
    let start = std::time::Instant::now();
    let mut c = switchboard::nav::Confirmations::default();
    c.begin(
        pending("0x1", start),
        Some("0x1"),
        start + std::time::Duration::from_millis(3),
    );
    assert!(c.deadline().is_none());
    assert_eq!(c.samples.len(), 1);
    assert_eq!(c.samples[0]["verified_us"], 3_000);
    assert_eq!(c.failures, 0);
    assert!(
        c.expire(start + std::time::Duration::from_millis(600))
            .is_none()
    );
    assert_eq!(c.failures, 0);
}

fn one_route() -> std::collections::HashMap<switchboard::model::location::Location, Route> {
    let panes = json!([{"tty_name":"/dev/null", "pane_id":0, "window_id":0}]);
    let clients =
        json!([{"pid":100, "mapped":true, "title":"terminal [sbw:100:0]", "address":"0x100"}]);
    joined(panes, clients, Some(100), Some("/tmp/gui-sock-100"), None)
}

#[test]
fn should_focus_with_the_last_good_route_when_the_refresh_is_stale() {
    let routes = one_route();
    let tty = *routes.keys().next().unwrap();
    let now = std::time::Instant::now();
    let sampled = now;
    let later = now + std::time::Duration::from_secs(30);
    let (route, stale) = route_for_command(&routes, tty, sampled, later).unwrap();
    assert_eq!(route.window.address, "0x100");
    assert!(stale);
    let (_, stale) = route_for_command(&routes, tty, sampled, now).unwrap();
    assert!(!stale);
    assert!(
        route_for_command(
            &routes,
            switchboard::model::location::Location::Tty(tty.tty().unwrap() + 1),
            sampled,
            later
        )
        .is_none()
    );
}

#[test]
fn should_keep_the_previous_map_when_a_refresh_fails() {
    let (tx, rx) = tokio::sync::watch::channel(std::sync::Arc::new(1));
    let mut failure = None;
    assert!(publish_refresh(&tx, Err(std::io::Error::other("timeout")), &mut failure).is_none());
    assert_eq!(**rx.borrow(), 1);
    assert!(publish_refresh(&tx, Ok(2), &mut failure).is_some());
    assert_eq!(**rx.borrow(), 2);
}

#[test]
fn should_remember_a_refresh_failure_once_when_the_same_error_repeats() {
    let (tx, rx) = tokio::sync::watch::channel(std::sync::Arc::new(1));
    let mut failure = None;
    for _ in 0..2 {
        assert!(
            publish_refresh(&tx, Err(std::io::Error::other("timeout")), &mut failure).is_none()
        );
        assert_eq!(failure.as_deref(), Some("timeout"));
    }
    assert_eq!(**rx.borrow(), 1);
}

#[test]
fn should_forget_the_refresh_failure_when_a_refresh_succeeds() {
    let (tx, rx) = tokio::sync::watch::channel(std::sync::Arc::new(1));
    let mut failure = None;
    assert!(publish_refresh(&tx, Err(std::io::Error::other("timeout")), &mut failure).is_none());
    assert!(publish_refresh(&tx, Ok(2), &mut failure).is_some());
    assert_eq!(failure, None);
    assert_eq!(**rx.borrow(), 2);
}

#[test]
fn should_record_a_new_failure_when_the_error_text_changes() {
    let (tx, _rx) = tokio::sync::watch::channel(std::sync::Arc::new(1));
    let mut failure = None;
    publish_refresh(&tx, Err(std::io::Error::other("timeout")), &mut failure);
    publish_refresh(
        &tx,
        Err(std::io::Error::other("No such file or directory")),
        &mut failure,
    );
    assert_eq!(failure.as_deref(), Some("No such file or directory"));
}

#[test]
fn should_remember_an_empty_error_text_when_the_error_has_no_message() {
    let (tx, _rx) = tokio::sync::watch::channel(std::sync::Arc::new(1));
    let mut failure = None;
    assert!(publish_refresh(&tx, Err(std::io::Error::other("")), &mut failure).is_none());
    assert_eq!(failure.as_deref(), Some(""));
}

fn target(pid: i32, status: u8) -> switchboard::model::live::Target {
    switchboard::model::live::Target {
        key: switchboard::process::ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        }
        .into(),
        location: Some(switchboard::model::location::Location::Tty(pid)),
        title: String::new(),
        project: String::new(),
        session: None,
        observed_at: 0,
        status: switchboard::model::status::Status::from_u8(status),
        suspended: false,
        status_since: 0,
        harness: switchboard::Harness::Claude,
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

fn suspended_target(pid: i32, status: u8) -> switchboard::model::live::Target {
    switchboard::model::live::Target {
        suspended: true,
        ..target(pid, status)
    }
}

#[test]
fn should_leave_a_suspended_session_out_of_the_attention_ring_when_other_sessions_need_attention() {
    let view = switchboard::model::live::LiveView {
        targets: vec![suspended_target(1, 3), target(2, 3), target(3, 2)],
        ..Default::default()
    };
    let key = |pid| {
        switchboard::model::agents::AgentKey::Process(switchboard::process::ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        })
    };
    let mut seen = Vec::new();
    let mut at = Some(key(2));
    for from in [None, Some(key(1)), Some(key(2)), Some(key(3))] {
        if let Some(next) = switchboard::nav::choose(&view, from, "attention") {
            seen.push(next.process().unwrap().pid);
        }
    }
    assert_eq!(seen, vec![2, 2, 2]);
    for _ in 0..4 {
        at = switchboard::nav::choose(&view, at, "attention").or(at);
        seen.push(at.unwrap().process().unwrap().pid);
    }
    assert!(!seen.contains(&1), "{seen:?}");
    assert_eq!(
        switchboard::nav::choose(&view, Some(key(3)), "next"),
        Some(key(1))
    );
    assert_eq!(
        switchboard::nav::choose(&view, Some(key(2)), "prev"),
        Some(key(1))
    );
}

#[test]
fn should_never_pick_a_suspended_permission_row_when_cycling_in_attention_mode() {
    let view = switchboard::model::live::LiveView {
        targets: vec![suspended_target(1, 3), target(2, 3), target(3, 2)],
        ..Default::default()
    };
    let id = |pid| {
        switchboard::federation::RowId::Local(
            switchboard::process::ProcessKey {
                pid,
                starttime: 1,
                boot: 1,
            }
            .into(),
        )
    };
    for from in [None, Some(id(1)), Some(id(2)), Some(id(3))] {
        for command in ["next", "prev", "cycle"] {
            let got = switchboard::nav::choose_any(&view, &[], from.as_ref(), command, true);
            assert_ne!(got, Some(id(1)), "{from:?} {command}");
        }
    }
    assert_eq!(
        switchboard::nav::choose_any(&view, &[], Some(&id(2)), "next", false),
        Some(id(3))
    );
    assert_eq!(
        switchboard::nav::choose_any(&view, &[], Some(&id(3)), "next", false),
        Some(id(1))
    );
}

fn reported_target(pid: i32, status: u8) -> switchboard::model::live::Target {
    switchboard::model::live::Target {
        harness: switchboard::Harness::from_name("aider").unwrap(),
        session: Some(format!("aider:{pid}")),
        title: "aider".into(),
        location: None,
        ..target(pid, status)
    }
}

#[test]
fn should_skip_reported_rows_when_cycling_next_prev_cycle_and_attention() {
    let view = switchboard::model::live::LiveView {
        targets: vec![
            target(1, 2),
            reported_target(2, 3),
            target(3, 2),
            reported_target(4, 3),
        ],
        ..Default::default()
    };
    let key = |pid| {
        switchboard::model::agents::AgentKey::Process(switchboard::process::ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        })
    };
    let id = |pid| switchboard::federation::RowId::Local(key(pid));
    for command in ["next", "prev", "cycle", "attention"] {
        for from in [None, Some(1), Some(2), Some(3), Some(4)] {
            let got = switchboard::nav::choose(&view, from.map(key), command)
                .map(|k| k.process().unwrap().pid);
            assert!(
                matches!(got, Some(1 | 3) | None),
                "{command} {from:?} {got:?}"
            );
            let got =
                switchboard::nav::choose_any(&view, &[], from.map(id).as_ref(), command, false);
            assert_ne!(got, Some(id(2)), "{command} {from:?}");
            assert_ne!(got, Some(id(4)), "{command} {from:?}");
        }
    }
    assert_eq!(
        switchboard::nav::choose(&view, Some(key(1)), "next"),
        Some(key(3))
    );
    assert_eq!(
        switchboard::nav::choose(&view, Some(key(1)), "attention"),
        Some(key(3))
    );
}

#[test]
fn should_return_none_when_focusing_a_reported_row_by_selector_or_session() {
    let view = switchboard::model::live::LiveView {
        targets: vec![target(1, 2), reported_target(2, 3)],
        ..Default::default()
    };
    let boot = u128::MAX;
    for command in [
        "focus 2:1".to_string(),
        format!("focus boot:{boot:032x}:pid:2:start:1"),
        "focus aider:2".to_string(),
    ] {
        assert_eq!(
            switchboard::nav::choose(&view, None, &command),
            None,
            "{command}"
        );
    }
    assert!(switchboard::nav::choose(&view, None, "focus 1:1").is_some());
}

#[test]
fn should_return_none_when_only_reported_rows_are_live() {
    let view = switchboard::model::live::LiveView {
        targets: vec![reported_target(2, 3)],
        ..Default::default()
    };
    for command in ["next", "prev", "cycle", "attention"] {
        assert_eq!(
            switchboard::nav::choose(&view, None, command),
            None,
            "{command}"
        );
    }
}

#[test]
fn should_mark_reported_rows_not_navigable_when_listing_live_json() {
    let view = switchboard::model::live::LiveView {
        targets: vec![target(1, 2), reported_target(2, 3)],
        ..Default::default()
    };
    let json = view.json();
    let rows = json["targets"].as_array().unwrap();
    assert_eq!(
        (rows[0]["agent"].as_str(), rows[0]["navigable"].as_bool()),
        (Some("claude"), Some(true))
    );
    assert_eq!(
        (rows[1]["agent"].as_str(), rows[1]["navigable"].as_bool()),
        (Some("aider"), Some(false))
    );
}

fn custom_target(pid: i32, status: u8) -> switchboard::model::live::Target {
    switchboard::model::live::Target {
        harness: switchboard::Harness::from_name("aider").unwrap(),
        title: "aider".into(),
        ..target(pid, status)
    }
}

#[test]
fn should_visit_custom_rows_with_a_tty_and_skip_those_without_when_cycling() {
    let view = switchboard::model::live::LiveView {
        targets: vec![
            target(1, 2),
            custom_target(2, 3),
            target(3, 2),
            reported_target(4, 3),
        ],
        ..Default::default()
    };
    let key = |pid| {
        switchboard::model::agents::AgentKey::Process(switchboard::process::ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        })
    };
    assert_eq!(
        switchboard::nav::choose(&view, Some(key(1)), "next"),
        Some(key(2))
    );
    assert_eq!(
        switchboard::nav::choose(&view, Some(key(2)), "next"),
        Some(key(3))
    );
    assert_eq!(
        switchboard::nav::choose(&view, Some(key(3)), "next"),
        Some(key(1))
    );
    assert_eq!(
        switchboard::nav::choose(&view, Some(key(1)), "prev"),
        Some(key(3))
    );
    assert_eq!(
        switchboard::nav::choose(&view, Some(key(1)), "attention"),
        Some(key(2))
    );
    for command in ["next", "prev", "cycle", "attention"] {
        for from in [None, Some(1), Some(2), Some(3), Some(4)] {
            let got = switchboard::nav::choose(&view, from.map(key), command);
            assert_ne!(got, Some(key(4)), "{command} {from:?}");
        }
    }
}

#[test]
fn should_list_a_custom_row_with_a_tty_as_navigable_when_listing_live_json() {
    let view = switchboard::model::live::LiveView {
        targets: vec![custom_target(2, 3)],
        ..Default::default()
    };
    let json = view.json();
    let row = &json["targets"][0];
    assert_eq!(
        (row["agent"].as_str(), row["navigable"].as_bool()),
        (Some("aider"), Some(true))
    );
}

#[test]
fn should_ring_waiting_with_working_and_scheduled_with_idle_when_picking_attention() {
    use switchboard::{model::status::Status, nav::attention_pick};
    let rows = [
        (1, Status::Waiting),
        (2, Status::Scheduled),
        (3, Status::Unknown),
    ];
    assert_eq!(attention_pick(&rows, None), Some(2));
    assert_eq!(attention_pick(&rows, Some(&2)), None);
    assert_eq!(attention_pick(&rows, Some(&1)), Some(2));
    let busy = [
        (1, Status::Waiting),
        (2, Status::Working),
        (3, Status::Suspended),
    ];
    assert_eq!(attention_pick(&busy, Some(&1)), Some(2));
    assert_eq!(attention_pick(&busy, Some(&2)), Some(1));
}

#[test]
fn should_ring_limited_with_idle_when_picking_attention() {
    use switchboard::{model::status::Status, nav::attention_pick};
    let rows = [(1, Status::Working), (2, Status::Limited)];
    assert_eq!(attention_pick(&rows, None), Some(2));
}
