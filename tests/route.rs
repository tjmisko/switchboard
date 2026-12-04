use switchboard::{
    model::location::Location,
    route::{Marker, WindowHint, join},
    terminal::{Pane, PaneHandle, Terminal},
    wm::Window,
};

fn marker(gui: Option<i64>, window: Option<u64>) -> Marker {
    Marker { gui, window }
}

fn pane(tty: i32, window: WindowHint) -> Pane {
    Pane {
        tty,
        terminal: Terminal::WezTerm,
        handle: PaneHandle::Window,
        window,
        focused: true,
        tab: 0,
        col: 0,
        row: 0,
        title: String::new(),
    }
}

fn window(address: &str, pid: i32, title: &str, tag: Option<&str>) -> Window {
    Window {
        address: address.into(),
        pid,
        class: "terminal".into(),
        title: title.into(),
        tag: tag.map(String::from),
        workspace: 1,
        at: (0, 0),
        focused: false,
    }
}

#[test]
fn should_print_and_parse_a_marker_to_the_same_value_when_each_part_is_set_or_any() {
    for gui in [None, Some(0), Some(67353)] {
        for window in [None, Some(0), Some(14)] {
            let marker = marker(gui, window);
            assert_eq!(Marker::parse(&marker.to_string()), Some(marker), "{marker}");
        }
    }
    assert_eq!(marker(Some(7), None).to_string(), "[sbw:7:*]");
    assert_eq!(marker(None, Some(3)).to_string(), "[sbw:*:3]");
}

#[test]
fn should_reject_a_marker_when_the_text_is_malformed() {
    for bad in [
        "",
        "bash",
        "[sbw:1:2",
        "[sbw:1:]",
        "[sbw::2]",
        "[sbw:a:2]",
        "[sbw:1:2:3]",
        "[sbw:-1:2]",
        "[sbw:+1:2]",
        "x[sbw:1:2]",
    ] {
        assert_eq!(Marker::parse(bad), None, "{bad}");
    }
}

#[test]
fn should_read_the_trailing_marker_when_a_title_ends_with_one() {
    let found = Marker::trailing("working [sbp:0] [sbw:100:2] \t");
    assert_eq!(found, Some(marker(Some(100), Some(2))));
    for none in ["", "[sbw:1:2] sleep", "[sbw:*:2]", "[sbw:1:*]", "[sbw:1:2"] {
        assert_eq!(Marker::trailing(none), None, "{none}");
    }
}

#[test]
fn should_fit_a_pane_with_any_gui_marker_to_the_window_of_the_matching_pid() {
    let carried = marker(Some(100), Some(4));
    assert!(marker(None, Some(4)).fits(carried, 100));
    assert!(!marker(None, Some(4)).fits(carried, 101));
    assert!(!marker(None, Some(5)).fits(carried, 100));
    assert!(marker(Some(100), Some(4)).fits(carried, 999));
    assert!(!marker(Some(101), Some(4)).fits(carried, 100));
}

#[test]
fn should_join_a_pane_with_an_any_gui_marker_to_the_window_titled_with_the_matching_pid() {
    let windows = vec![
        window("a", 100, "t [sbw:100:0]", None),
        window("b", 200, "t [sbw:200:0]", None),
    ];
    let panes = vec![pane(5, WindowHint::Marker(marker(None, Some(0))))];
    assert!(join(&panes, &windows).is_empty());
    let windows = vec![windows[1].clone()];
    let routes = join(&panes, &windows);
    assert_eq!(routes[&Location::Tty(5)].window.address, "b");
}

#[test]
fn should_prefer_the_exact_window_over_the_app_level_window_when_both_match() {
    let windows = vec![
        window("pid:100", 100, "", Some("[sbw:100:*]")),
        window(
            "ax:100:[sbw:100:1]",
            100,
            "x [sbw:100:1]",
            Some("[sbw:100:1]"),
        ),
    ];
    let panes = vec![
        pane(5, WindowHint::Marker(marker(Some(100), Some(1)))),
        pane(6, WindowHint::Marker(marker(Some(100), Some(9)))),
    ];
    let routes = join(&panes, &windows);
    assert_eq!(
        routes[&Location::Tty(5)].window.address,
        "ax:100:[sbw:100:1]"
    );
    assert_eq!(routes[&Location::Tty(6)].window.address, "pid:100");
}

#[test]
fn should_use_the_app_level_window_when_two_exact_windows_claim_the_pane() {
    let windows = vec![
        window("pid:100", 100, "", Some("[sbw:100:*]")),
        window("a", 100, "a [sbw:100:1]", None),
        window("b", 100, "b [sbw:100:1]", None),
    ];
    let panes = vec![pane(5, WindowHint::Marker(marker(Some(100), Some(1))))];
    assert_eq!(
        join(&panes, &windows)[&Location::Tty(5)].window.address,
        "pid:100"
    );
}

#[test]
fn should_not_join_a_pane_when_a_window_carries_an_app_level_tag_for_another_pid() {
    let windows = vec![window("x", 300, "", Some("[sbw:200:*]"))];
    let panes = vec![pane(5, WindowHint::Marker(marker(Some(200), Some(0))))];
    assert!(join(&panes, &windows).is_empty());
}

#[test]
fn should_join_a_tmux_pane_through_its_host_pane_to_the_hosts_window() {
    let windows = vec![window("w", 100, "", None)];
    let panes = vec![
        pane(10, WindowHint::Pid(100)),
        pane(11, WindowHint::HostTty(10)),
    ];
    let routes = join(&panes, &windows);
    let route = &routes[&Location::Tty(11)];
    assert_eq!(route.window.address, "w");
    assert_eq!(
        route.chain.iter().map(|p| p.tty).collect::<Vec<_>>(),
        [10, 11]
    );
    assert_eq!(route.pane().tty, 11);
}

#[test]
fn should_stop_resolving_when_host_ttys_form_a_cycle() {
    let windows = vec![window("w", 100, "", None)];
    let panes = vec![
        pane(10, WindowHint::HostTty(11)),
        pane(11, WindowHint::HostTty(10)),
        pane(12, WindowHint::HostTty(12)),
    ];
    assert!(join(&panes, &windows).is_empty());
}

#[test]
fn should_not_join_a_pane_when_its_host_pane_is_ambiguous_or_missing() {
    let windows = vec![window("w", 100, "", None)];
    let panes = vec![
        pane(10, WindowHint::Pid(100)),
        pane(10, WindowHint::Pid(100)),
        pane(11, WindowHint::HostTty(10)),
        pane(12, WindowHint::HostTty(99)),
    ];
    let routes = join(&panes, &windows);
    assert!(!routes.contains_key(&Location::Tty(11)));
    assert!(!routes.contains_key(&Location::Tty(12)));
}
