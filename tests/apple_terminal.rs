#![cfg(target_os = "macos")]
use serde_json::json;
use switchboard::{
    route::{WindowHint, join},
    terminal::{
        PaneHandle, Terminal,
        apple_terminal::{is_terminal_app, parse_panes, script_args},
    },
    wm::scripted_app_window,
};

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
    assert!(
        panes
            .iter()
            .all(|p| p.terminal == Terminal::AppleTerminal && p.window == WindowHint::Pid(500))
    );
    let handles: Vec<_> = panes.iter().map(|p| p.handle.clone()).collect();
    let handle = |window, tty: &str| PaneHandle::AppleTerminal {
        window,
        tty: tty.into(),
    };
    assert_eq!(
        handles,
        [
            handle(6890, "/dev/tty"),
            handle(6890, "/dev/null"),
            handle(6821, "/dev/zero")
        ]
    );
    assert_eq!(panes.iter().map(|p| p.tab).collect::<Vec<_>>(), [0, 1, 0]);
}

#[test]
fn should_focus_only_the_selected_tab_of_the_front_window() {
    let focused: Vec<bool> = parse_panes(&terminal_list(), 500)
        .iter()
        .map(|p| p.focused)
        .collect();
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
    assert!(
        parse_panes(
            &json!({"id": [], "index": [], "tty": [], "selected": []}),
            9
        )
        .is_empty()
    );
}

#[test]
fn should_join_terminal_tabs_to_the_scripted_app_window() {
    let panes = parse_panes(&terminal_list(), 500);
    let windows = vec![
        scripted_app_window(500, "terminal", Some(500)),
        scripted_app_window(501, "terminal", None),
    ];
    let routes = join(&panes, &windows);
    assert_eq!(routes.len(), 3);
    assert!(routes.values().all(|r| r.window.address == "pid:500"));
    let focused: Vec<switchboard::model::location::Location> = routes
        .iter()
        .filter(|(_, r)| r.focused())
        .map(|(tty, _)| *tty)
        .collect();
    assert_eq!(focused, [panes[1].location()]);
}

#[test]
fn should_focus_no_terminal_route_when_terminal_is_not_front_most() {
    let panes = parse_panes(&terminal_list(), 500);
    let routes = join(&panes, &[scripted_app_window(500, "terminal", Some(42))]);
    assert!(routes.values().all(|r| !r.focused()));
}

#[test]
fn should_accept_only_terminal_app_when_a_process_is_named_terminal() {
    assert!(is_terminal_app(
        "/System/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal"
    ));
    assert!(is_terminal_app(
        "/Applications/Utilities/Terminal.app/Contents/MacOS/Terminal"
    ));
    assert!(!is_terminal_app("/usr/local/bin/Terminal"));
    assert!(!is_terminal_app("Terminal"));
    assert!(!is_terminal_app(
        "/tmp/Terminal.app/Contents/MacOS/Terminal-helper"
    ));
    assert!(!is_terminal_app(""));
}

#[test]
fn should_pass_each_script_line_as_an_expression_before_the_arguments() {
    let args = script_args(&["on run argv", "end run"], &["6821", "/dev/ttys005"]);
    assert_eq!(
        args,
        ["-e", "on run argv", "-e", "end run", "6821", "/dev/ttys005"]
    );
}

#[test]
fn should_keep_an_argument_whole_when_it_looks_like_a_flag_or_holds_quotes() {
    let args = script_args(&["x"], &["-e", "a\" & b"]);
    assert_eq!(args, ["-e", "x", "-e", "a\" & b"]);
}

#[test]
fn should_skip_a_dead_tab_when_a_live_tab_reuses_its_tty() {
    let list = json!({
        "id": [7101, 6822, 7099],
        "index": [1, 2, 3],
        "tty": [["/dev/null"], ["/dev/tty"], ["/dev/tty"]],
        "selected": [[true], [true], [true]],
        "processes": [[["login", "-zsh", "claude"]], [[]], [["login", "-zsh", "claude"]]]
    });
    let panes = parse_panes(&list, 500);
    let windows: Vec<_> = panes
        .iter()
        .map(|p| match &p.handle {
            PaneHandle::AppleTerminal { window, .. } => *window,
            other => panic!("unexpected handle {other:?}"),
        })
        .collect();
    assert_eq!(windows, [7101, 7099]);
}

#[test]
fn should_keep_tabs_when_the_listing_has_no_process_column() {
    let list = json!({"id": [1], "index": [1], "tty": [["/dev/tty"]], "selected": [[true]]});
    assert_eq!(parse_panes(&list, 500).len(), 1);
}
