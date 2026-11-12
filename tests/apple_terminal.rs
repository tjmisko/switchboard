use switchboard::{
    apple_terminal::parse_panes,
    nav::join,
    terminal::{PaneHandle, Terminal, WindowHint},
    wm::scripted_app_window,
};
use serde_json::json;

fn terminal_list() -> serde_json::Value {
    json!({
        "id": [6890, 6821],
        "index": [1, 2],
        "tty": [["/dev/tty", "/dev/null"], ["/dev/zero"]],
        "selected": [[false, true], [true]]
    })
}

#[test]
fn should_list_a_pane_per_tab_when_terminal_answers() {
    let panes = parse_panes(&terminal_list(), 500);
    assert_eq!(panes.len(), 3);
    assert!(panes.iter().all(|p| p.terminal == Terminal::AppleTerminal && p.window == WindowHint::Pid(500)));
    let handles: Vec<_> = panes.iter().map(|p| p.handle.clone()).collect();
    assert_eq!(handles[0], PaneHandle::AppleTerminal { app: 500, window: 6890, tab: 1 });
    assert_eq!(handles[1], PaneHandle::AppleTerminal { app: 500, window: 6890, tab: 2 });
    assert_eq!(handles[2], PaneHandle::AppleTerminal { app: 500, window: 6821, tab: 1 });
}

#[test]
fn should_focus_only_the_selected_tab_of_the_front_window() {
    let focused: Vec<bool> = parse_panes(&terminal_list(), 500).iter().map(|p| p.focused).collect();
    assert_eq!(focused, [false, true, false]);
}

#[test]
fn should_skip_tabs_when_the_listing_is_malformed_or_ragged() {
    let list = json!({
        "id": [1, "two", 3],
        "index": [1],
        "tty": [["/dev/tty", 5, "/no/such/tty"], ["/dev/tty"]],
        "selected": [[true]]
    });
    let panes = parse_panes(&list, 9);
    assert_eq!(panes.len(), 1);
    assert!(panes[0].focused);
    assert!(parse_panes(&json!({}), 9).is_empty());
    assert!(parse_panes(&json!(null), 9).is_empty());
    assert!(parse_panes(&json!({"id": [], "index": [], "tty": [], "selected": []}), 9).is_empty());
}

#[test]
fn should_join_terminal_tabs_to_the_scripted_app_window() {
    let panes = parse_panes(&terminal_list(), 500);
    let windows = vec![scripted_app_window(500, Some(500)), scripted_app_window(501, None)];
    let routes = join(&panes, &windows);
    assert_eq!(routes.len(), 3);
    assert!(routes.values().all(|r| r.window.address == "pid:500"));
    let focused: Vec<i32> = routes.iter().filter(|(_, r)| r.focused()).map(|(tty, _)| *tty).collect();
    assert_eq!(focused, [panes[1].tty]);
}

#[test]
fn should_focus_no_terminal_route_when_terminal_is_not_front_most() {
    let panes = parse_panes(&terminal_list(), 500);
    let routes = join(&panes, &[scripted_app_window(500, Some(42))]);
    assert!(routes.values().all(|r| !r.focused()));
}
