use serde_json::{Value, json};
use std::path::Path;
use switchboard::{
    route::join,
    terminal::{PaneHandle, parse_wezterm_panes},
    wm::parse_hyprland_windows,
};

fn fixture(path: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(path);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

#[cfg(target_os = "linux")]
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn should_parse_windows_when_given_captured_hyprland_clients() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    assert_eq!(windows.len(), 3);
    assert_eq!(windows[0].workspace, 4);
    assert_eq!(windows[0].at, (8, 38));
    assert!(windows[0].focused);
    assert!(!windows[1].focused);
}

#[test]
fn should_skip_unmapped_windows_when_parsing_hyprland_clients() {
    let clients = json!([
        {"address":"0x1", "pid":1, "mapped":false},
        {"address":"0x2", "pid":2, "mapped":true},
    ]);
    let windows = parse_hyprland_windows(&clients);
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].workspace, 0);
}

#[test]
fn should_return_nothing_when_hyprland_output_is_malformed() {
    for bad in [json!(null), json!({}), json!("x"), json!([1, null, "x"])] {
        assert!(parse_hyprland_windows(&bad).is_empty());
    }
}

#[test]
fn should_parse_panes_when_given_captured_wezterm_list() {
    let panes = parse_wezterm_panes(&fixture("wezterm/list.json"), Some(2450648), None, None);
    assert_eq!(panes.len(), 3);
    assert_eq!(panes[1].tab, 1, "the first tab of window 8");
    assert_eq!(panes[2].tab, 2);
    assert!(matches!(
        panes[0].handle,
        PaneHandle::WezTerm {
            gui: Some(2450648),
            window: 7,
            pane: 9,
            ..
        }
    ));
}

#[test]
fn should_return_no_panes_when_wezterm_output_is_malformed() {
    for bad in [
        json!(null),
        json!({}),
        json!([{"pane_id":1}]),
        json!([{"tty_name":"/dev/null"}]),
    ] {
        assert!(parse_wezterm_panes(&bad, None, None, None).is_empty());
    }
}

#[test]
fn should_give_no_route_when_two_windows_carry_the_same_tag() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let list = json!([{"tty_name":"/dev/null", "pane_id":1, "window_id":0}]);
    let panes = parse_wezterm_panes(&list, Some(2450648), None, None);
    assert!(join(&panes, &windows).is_empty());
    let panes = parse_wezterm_panes(&list, Some(2448536), None, None);
    assert_eq!(join(&panes, &windows).len(), 1);
}

#[test]
fn should_route_by_pid_when_the_hint_is_a_pid_and_unique() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let mut panes = parse_wezterm_panes(
        &json!([{"tty_name":"/dev/null", "pane_id":1, "window_id":0}]),
        None,
        None,
        None,
    );
    panes[0].window = switchboard::route::WindowHint::Pid(2448536);
    assert_eq!(join(&panes, &windows).len(), 1);
    panes[0].window = switchboard::route::WindowHint::Pid(2450648);
    assert!(join(&panes, &windows).is_empty());
}

#[cfg(target_os = "linux")]
#[test]
fn should_reject_a_window_address_when_it_is_not_hex() {
    use switchboard::wm::Wm;
    let rt = runtime();
    for bad in ["", "0x", "1234", "0xzz", "0x1; rm"] {
        assert!(rt.block_on(Wm::Hyprland.focus(bad)).is_err(), "{bad}");
    }
}

#[test]
fn should_return_no_pane_when_the_tty_name_does_not_resolve() {
    let list = json!([{"tty_name":"/nonexistent/pty", "pane_id":1, "window_id":0}]);
    assert!(parse_wezterm_panes(&list, None, None, None).is_empty());
}

/// (pane id, tab position) of each parsed pane.
fn tab_positions(list: serde_json::Value) -> Vec<(u64, u64)> {
    parse_wezterm_panes(&list, Some(1), None, None)
        .iter()
        .map(|p| match p.handle {
            PaneHandle::WezTerm { pane, .. } => (pane, p.tab),
            _ => unreachable!("a WezTerm list gives WezTerm panes"),
        })
        .collect()
}

#[test]
fn should_number_tabs_by_bar_order_when_tab_ids_are_out_of_order() {
    // Tab 11 was dragged before tab 10: the list follows the bar, not the ids.
    let panes = tab_positions(json!([
        {"tty_name":"/dev/null", "pane_id":1, "window_id":0, "tab_id":11},
        {"tty_name":"/dev/null", "pane_id":2, "window_id":0, "tab_id":10},
        {"tty_name":"/dev/null", "pane_id":3, "window_id":0, "tab_id":4},
    ]));
    assert_eq!(panes, [(1, 1), (2, 2), (3, 3)]);
}

#[test]
fn should_give_split_panes_their_tab_position_when_they_share_a_tab() {
    let panes = tab_positions(json!([
        {"tty_name":"/dev/null", "pane_id":1, "window_id":0, "tab_id":7},
        {"tty_name":"/dev/null", "pane_id":2, "window_id":0, "tab_id":7},
        {"tty_name":"/dev/null", "pane_id":3, "window_id":0, "tab_id":2},
    ]));
    assert_eq!(panes, [(1, 1), (2, 1), (3, 2)]);
}

#[test]
fn should_count_tabs_per_window_when_several_windows_are_listed() {
    let panes = tab_positions(json!([
        {"tty_name":"/dev/null", "pane_id":1, "window_id":0, "tab_id":5},
        {"tty_name":"/dev/null", "pane_id":2, "window_id":3, "tab_id":6},
        {"tty_name":"/dev/null", "pane_id":3, "window_id":0, "tab_id":8},
        {"tty_name":"/dev/null", "pane_id":4, "window_id":3, "tab_id":9},
    ]));
    assert_eq!(panes, [(1, 1), (2, 1), (3, 2), (4, 2)]);
}

#[test]
fn should_still_count_a_tab_when_its_pane_has_no_tty() {
    // A missing tty drops the pane, not its tab: later tabs keep their bar position.
    let panes = tab_positions(json!([
        {"pane_id":1, "window_id":0, "tab_id":5},
        {"tty_name":"/dev/null", "pane_id":2, "window_id":0, "tab_id":6},
    ]));
    assert_eq!(panes, [(2, 2)]);
}

#[test]
fn should_put_panes_without_a_tab_id_in_one_tab_when_the_field_is_missing() {
    let panes = tab_positions(json!([
        {"tty_name":"/dev/null", "pane_id":1, "window_id":0},
        {"tty_name":"/dev/null", "pane_id":2, "window_id":0},
    ]));
    assert_eq!(panes, [(1, 1), (2, 1)]);
}
