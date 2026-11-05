use switchboard::nav::{join, join_for_gui};
use serde_json::json;

#[test]
fn duplicate_window_numbers_require_the_gui_identity() {
    let panes = json!([{"tty_name":"/dev/null", "pane_id":0, "window_id":0}]);
    let clients = json!([
        {"pid":100, "mapped":true, "title":"terminal [sbw:100:0]", "address":"0x100"},
        {"pid":200, "mapped":true, "title":"terminal [sbw:200:0]", "address":"0x200"}
    ]);
    assert!(join(&panes, &clients).is_empty());
    let routes = join_for_gui(
        &panes,
        &clients,
        Some(100),
        Some(std::path::Path::new("/tmp/gui-sock-100")),
    );
    assert_eq!(routes.len(), 1);
    let route = routes.values().next().unwrap();
    assert_eq!(route.address, "0x100");
    assert_eq!(
        route.socket.as_deref(),
        Some(std::path::Path::new("/tmp/gui-sock-100"))
    );
}

#[test]
fn waybar_selectors_reject_a_different_boot() {
    use switchboard::{
        Harness, Process, Switchboard,
        events::{Event, EventKind},
        live::LiveView,
        nav::choose,
    };
    let mut board = Switchboard::new();
    let process = Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: None,
        state: procfs::process::ProcState::Sleeping,
        starttime: 100,
        boot: 1,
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
        Some(key)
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
    let route = join(&panes, &clients).into_values().next().unwrap();
    let place = route.place.unwrap();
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
        let route = join(&panes, &json!([client])).into_values().next().unwrap();
        assert!(route.place.is_none());
    }
}

fn two_tabs_in_one_window() -> (
    std::collections::HashMap<i32, switchboard::nav::Route>,
    serde_json::Value,
) {
    let panes = json!([
        {"tty_name":"/dev/null", "pane_id":3, "window_id":1, "tab_id":3, "is_active":true},
        {"tty_name":"/dev/zero", "pane_id":4, "window_id":1, "tab_id":4, "is_active":true}
    ]);
    let clients = json!([{"pid":100, "mapped":true, "title":"t [sbw:100:1]", "address":"0x1"}]);
    (join(&panes, &clients), panes)
}

#[test]
fn should_pick_the_gui_focused_pane_when_tabs_share_a_window() {
    let (routes, panes) = two_tabs_in_one_window();
    assert_eq!(routes.len(), 2);
    let expected = routes
        .iter()
        .find(|(_, r)| r.pane == 4)
        .map(|(tty, _)| *tty);
    for _ in 0..50 {
        assert_eq!(
            switchboard::nav::focused_tty(
                &routes.clone().into_iter().collect(),
                &panes,
                Some("0x1"),
                Some(4)
            ),
            expected
        );
    }
}

#[test]
fn should_report_no_focus_when_fallback_is_ambiguous() {
    let (routes, panes) = two_tabs_in_one_window();
    assert_eq!(
        switchboard::nav::focused_tty(&routes, &panes, Some("0x1"), None),
        None
    );
}

#[test]
fn should_report_no_focus_when_another_window_is_active() {
    let (routes, panes) = two_tabs_in_one_window();
    assert_eq!(
        switchboard::nav::focused_tty(&routes, &panes, Some("0x2"), Some(4)),
        None
    );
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
            focused: true
        })
    );
    assert_eq!(
        parse_pane_state("pane-state 4321 9 3 false").map(|s| s.focused),
        Some(false)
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
    let routes = join_for_gui(&panes, &clients, Some(100), None);
    let tty = *routes.keys().next().unwrap();
    let state = |gui, window, pane| PaneState {
        gui,
        window,
        pane,
        focused: true,
    };
    assert_eq!(pane_tty(&routes, &state(100, 0, 3)), Some(tty));
    assert_eq!(pane_tty(&routes, &state(200, 0, 3)), None);
    assert_eq!(pane_tty(&routes, &state(100, 1, 3)), None);
    assert_eq!(pane_tty(&routes, &state(100, 0, 4)), None);
}
