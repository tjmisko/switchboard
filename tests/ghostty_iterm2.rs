#![cfg(target_os = "macos")]
use serde_json::json;
use switchboard::{
    route::{WindowHint, join},
    terminal::{AppWindows, PaneHandle, Terminal, TerminalApp, ghostty, iterm2},
    wm::{scripted_app_window, terminal_windows},
};

fn listing() -> serde_json::Value {
    json!({
        "id": [[["g1", "g2"], ["g3"]], [["g4"]]],
        "tty": [[["/dev/tty", "/dev/null"], ["/dev/zero"]], [["/dev/random"]]],
        "current": "g2"
    })
}

#[test]
fn should_list_a_ghostty_pane_per_terminal_keyed_by_tty() {
    let panes = ghostty::parse_panes(&listing(), 600);
    assert_eq!(panes.len(), 4);
    assert!(
        panes
            .iter()
            .all(|p| p.terminal == Terminal::Ghostty && p.window == WindowHint::Pid(600))
    );
    assert_eq!(
        panes[1].handle,
        PaneHandle::Ghostty {
            tty: "/dev/null".into()
        }
    );
    assert_eq!(
        panes.iter().map(|p| p.focused).collect::<Vec<_>>(),
        [false, true, false, false]
    );
}

#[test]
fn should_list_an_iterm2_pane_per_session_keyed_by_tty() {
    let panes = iterm2::parse_panes(&listing(), 700);
    assert_eq!(panes.len(), 4);
    assert!(panes.iter().all(|p| p.terminal == Terminal::ITerm2));
    assert_eq!(
        panes[2].handle,
        PaneHandle::ITerm2 {
            tty: "/dev/zero".into()
        }
    );
    assert_eq!(
        panes.iter().map(|p| p.tab).collect::<Vec<_>>(),
        [0, 0, 1, 0]
    );
}

#[test]
fn should_report_ghostty_unsupported_when_the_tty_column_is_null() {
    assert!(ghostty::unsupported(
        &json!({"id": [[["g1"]]], "tty": null, "current": null})
    ));
    assert!(!ghostty::unsupported(&listing()));
    assert!(!ghostty::unsupported(&json!({})));
    assert!(!ghostty::unsupported(&json!({"tty": []})));
}

#[test]
fn should_claim_only_their_own_scripted_window_when_three_scripted_terminals_run() {
    let windows = [
        scripted_app_window(500, "terminal", None),
        scripted_app_window(600, "ghostty", None),
        scripted_app_window(700, "iterm2", None),
    ];
    let owner = |terminal: Terminal| -> Vec<i32> {
        windows
            .iter()
            .filter(|w| terminal.owns_window(&w.class))
            .map(|w| w.pid)
            .collect()
    };
    assert_eq!(owner(Terminal::AppleTerminal), [500]);
    assert_eq!(owner(Terminal::Ghostty), [600]);
    assert_eq!(owner(Terminal::ITerm2), [700]);
    assert!(!Terminal::Ghostty.asked(&windows[..1], |_| true));
    assert!(Terminal::ITerm2.asked(&windows, |_| false));
}

#[test]
fn should_list_one_window_per_scripted_app_with_its_class_when_terminal_windows_are_built() {
    let apps = [
        TerminalApp {
            pid: 600,
            class: "ghostty",
            windows: AppWindows::Scripted,
        },
        TerminalApp {
            pid: 700,
            class: "iterm2",
            windows: AppWindows::Scripted,
        },
    ];
    let windows = terminal_windows(&apps, Some(700), |_| Vec::new());
    let shape: Vec<_> = windows
        .iter()
        .map(|w| (w.address.as_str(), w.class.as_str(), w.focused))
        .collect();
    assert_eq!(
        shape,
        [("pid:600", "ghostty", false), ("pid:700", "iterm2", true)]
    );
}

#[test]
fn should_focus_the_current_ghostty_terminal_route_only_when_ghostty_is_front_most() {
    let panes = ghostty::parse_panes(&listing(), 600);
    let front = join(&panes, &[scripted_app_window(600, "ghostty", Some(600))]);
    let focused: Vec<_> = front
        .iter()
        .filter(|(_, r)| r.focused())
        .map(|(tty, _)| *tty)
        .collect();
    assert_eq!(focused, [panes[1].location()]);
    let behind = join(&panes, &[scripted_app_window(600, "ghostty", Some(1))]);
    assert_eq!(behind.len(), 4);
    assert!(behind.values().all(|r| !r.focused()));
}

#[test]
fn should_name_ghostty_and_iterm2_in_the_terminal_table() {
    let names: Vec<&str> = Terminal::ALL.iter().map(|t| t.name()).collect();
    assert!(names.contains(&"ghostty"));
    assert!(names.contains(&"iterm2"));
    assert!(Terminal::Ghostty.raises_own_window());
    assert!(Terminal::ITerm2.raises_own_window());
}
