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
fn should_report_ghostty_unsupported_only_when_its_version_is_before_1_4() {
    for old in ["1.3.1", "1.2", "0.9.0", "1.3.0-dev+abc"] {
        assert!(ghostty::unsupported(&json!({"version": old})), "{old}");
    }
    for new in ["1.4.0", "1.4", "1.10.2", "2.0.0", "1.4.0-dev+abc"] {
        assert!(!ghostty::unsupported(&json!({"version": new})), "{new}");
    }
    for unknown in [
        json!({}),
        json!({"version": null}),
        json!({"version": "tip"}),
        json!({"version": "1"}),
        json!({"version": 1.3}),
    ] {
        assert!(!ghostty::unsupported(&unknown), "{unknown}");
    }
}

#[test]
fn should_hold_ghostty_briefly_when_a_supported_version_lists_null_ttys() {
    let (backoff, kind, _) = ghostty::listing_hold(
        &json!({"version": "1.4.0", "id": null, "tty": null, "current": null}),
    )
    .unwrap();
    assert_eq!(kind, std::io::ErrorKind::Other);
    assert!(backoff <= std::time::Duration::from_secs(10));
    let (_, kind, _) = ghostty::listing_hold(&json!({"version": null, "tty": null})).unwrap();
    assert_eq!(kind, std::io::ErrorKind::Other);
}

#[test]
fn should_hold_ghostty_for_long_when_its_version_is_before_1_4() {
    let (backoff, kind, message) =
        ghostty::listing_hold(&json!({"version": "1.3.1", "id": null, "tty": null})).unwrap();
    assert_eq!(kind, std::io::ErrorKind::Unsupported);
    assert!(backoff >= std::time::Duration::from_secs(60));
    assert!(message.contains("1.4"));
}

#[test]
fn should_not_hold_ghostty_when_the_listing_has_ttys_or_no_windows() {
    let mut list = listing();
    list["version"] = json!("1.4.0");
    assert!(ghostty::listing_hold(&list).is_none());
    assert!(ghostty::listing_hold(&json!({})).is_none());
    assert!(ghostty::listing_hold(&json!({"version": "1.4.0", "id": [], "tty": []})).is_none());
}

#[test]
fn should_list_ghostty_panes_unfocused_when_the_id_column_is_null() {
    let list = json!({"version": "1.4.0", "id": null, "tty": [[["/dev/tty"]]], "current": null});
    let panes = ghostty::parse_panes(&list, 600);
    assert_eq!(panes.len(), 1);
    assert!(!panes[0].focused);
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
