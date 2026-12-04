use serde_json::json;
use std::time::{Duration, Instant};
use switchboard::{
    nav::{Confirmations, Pending, multi_window},
    route::WindowHint,
    route::{Marker, join},
    terminal::parse_wezterm_panes,
    wm::{
        Window, addresses_agree, app_address, ax_address, focused_address, parse_app_address,
        parse_ax_address,
    },
};

fn marker(gui: i64, window: u64) -> Marker {
    Marker {
        gui: Some(gui),
        window: Some(window),
    }
}

#[test]
fn should_keep_the_title_tag_when_the_wm_is_not_app_granular() {
    let panes = parse_wezterm_panes(
        &json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":4}]),
        Some(100),
        None,
        None,
    );
    assert_eq!(panes[0].window, WindowHint::Marker(marker(100, 4)));
}

#[test]
fn should_round_trip_an_app_address_when_it_is_formatted_and_parsed() {
    for pid in [1, 4242, i32::MAX] {
        assert_eq!(parse_app_address(&app_address(pid)), Some(pid));
    }
}

#[test]
fn should_reject_an_app_address_when_it_is_malformed() {
    for bad in [
        "",
        "pid:",
        "pid:0",
        "pid:-5",
        "pid:+5",
        "pid:1 2",
        "pid:12; rm",
        "0x1f",
        "10",
        "pid:99999999999",
        "PID:5",
    ] {
        assert_eq!(parse_app_address(bad), None, "{bad}");
    }
}

#[test]
fn should_confirm_when_the_active_address_becomes_the_target_gui() {
    let start = Instant::now();
    let mut c = Confirmations::default();
    c.begin(
        Pending::new(app_address(100), 42, 900, start),
        Some(&app_address(7)),
        start,
    );
    assert!(!c.confirm(&app_address(7), start));
    assert!(c.confirm(&app_address(100), start + Duration::from_millis(120)));
    assert_eq!(c.samples[0]["verified_us"], 120_000);
    assert_eq!(c.failures, 0);
}

#[test]
fn should_confirm_at_once_when_the_target_gui_is_already_frontmost() {
    let start = Instant::now();
    let mut c = Confirmations::default();
    c.begin(
        Pending::new(app_address(100), 42, 900, start),
        Some("pid:100"),
        start,
    );
    assert_eq!(c.samples.len(), 1);
    assert!(c.deadline().is_none());
}

#[test]
fn should_carry_the_token_and_nonce_when_building_the_raise_request() {
    let bytes = String::from_utf8(switchboard::announce::focus_var("s3cret", "42")).unwrap();
    assert!(bytes.starts_with("\x1b]1337;SetUserVar=SWITCHBOARD_FOCUS="));
    assert!(bytes.ends_with('\x07'));
    assert!(!bytes.contains("s3cret"));
    let value = &bytes["\x1b]1337;SetUserVar=SWITCHBOARD_FOCUS=".len()..bytes.len() - 1];
    assert_eq!(value, "czNjcmV0OjQy");
}

#[test]
fn should_read_the_trailing_marker_when_a_title_carries_one() {
    assert_eq!(
        Marker::trailing("◑ Switchboard macOS support [sbp:0] [sbw:67353:0]"),
        Some(marker(67353, 0))
    );
    assert_eq!(Marker::trailing("[sbw:1:22]  "), Some(marker(1, 22)));
    for bad in [
        "",
        "bash",
        "x [sbw:1:2] y",
        "[sbw:*:2]",
        "[sbw:1:]",
        "[sbw::2]",
        "[sbw:1:2",
        "[sbw:a:2]",
        "[sbw:1:2:3]",
    ] {
        assert_eq!(Marker::trailing(bad), None, "{bad}");
    }
}

#[test]
fn should_round_trip_an_ax_address_when_it_is_formatted_and_parsed() {
    for pid in [1, 67353, i32::MAX] {
        let address = ax_address(pid, "[sbw:67353:5]");
        assert_eq!(parse_ax_address(&address), Some((pid, "[sbw:67353:5]")));
    }
    for bad in [
        "",
        "ax:",
        "ax:5",
        "ax:5:",
        "ax:0:[x]",
        "ax:-1:[x]",
        "ax:a:[x]",
        "pid:5",
        "ax::[x]",
        "AX:5:[x]",
    ] {
        assert_eq!(parse_ax_address(bad), None, "{bad}");
    }
}

#[test]
fn should_name_the_focused_window_when_the_front_app_has_a_marked_focused_window() {
    assert_eq!(
        focused_address(100, Some("sleep [sbw:100:1]")),
        "ax:100:[sbw:100:1]"
    );
    assert_eq!(
        focused_address(100, Some("sleep [sbw:100:1]  ")),
        "ax:100:[sbw:100:1]"
    );
    assert_eq!(focused_address(100, Some("scratch")), "pid:100");
    assert_eq!(focused_address(100, None), "pid:100");
}

#[test]
fn should_confirm_only_the_target_window_when_two_windows_share_a_gui() {
    let start = Instant::now();
    let (a, b) = (
        ax_address(100, "[sbw:100:0]"),
        ax_address(100, "[sbw:100:1]"),
    );
    let mut c = Confirmations::default();
    c.begin(Pending::new(b.clone(), 42, 900, start), Some(&a), start);
    assert!(!c.confirm(&a, start));
    assert!(c.confirm(&b, start + Duration::from_millis(80)));
    assert_eq!(c.samples[0]["verified_us"], 80_000);
}

#[test]
fn should_agree_across_granularity_when_one_address_is_app_level_for_the_same_app() {
    assert!(addresses_agree("pid:100", "ax:100:[sbw:100:1]"));
    assert!(addresses_agree("ax:100:[sbw:100:1]", "pid:100"));
    assert!(addresses_agree("pid:100", "pid:100"));
    assert!(addresses_agree("ax:100:[sbw:100:1]", "ax:100:[sbw:100:1]"));
    assert!(!addresses_agree("pid:100", "ax:200:[sbw:200:1]"));
    assert!(!addresses_agree("ax:100:[sbw:100:1]", "pid:200"));
    assert!(!addresses_agree("ax:100:[sbw:100:1]", "ax:100:[sbw:100:2]"));
    assert!(!addresses_agree("pid:100", "pid:200"));
    assert!(!addresses_agree("pid:100", "0x100"));
}

#[test]
fn should_confirm_an_app_level_focus_when_a_window_of_that_app_comes_front() {
    let start = Instant::now();
    let mut c = Confirmations::default();
    c.begin(
        Pending::new(app_address(100), 42, 900, start),
        Some(&app_address(7)),
        start,
    );
    assert!(c.confirm(
        &ax_address(100, "[sbw:100:3]"),
        start + Duration::from_millis(60)
    ));
    let mut c = Confirmations::default();
    c.begin(
        Pending::new(app_address(100), 42, 900, start),
        Some(&ax_address(100, "[sbw:100:3]")),
        start,
    );
    assert_eq!(c.samples.len(), 1);
}

#[test]
fn should_confirm_a_window_focus_when_the_focused_window_has_no_marker() {
    let start = Instant::now();
    let mut c = Confirmations::default();
    c.begin(
        Pending::new(ax_address(100, "[sbw:100:3]"), 42, 900, start),
        Some(&app_address(7)),
        start,
    );
    assert!(!c.confirm(&app_address(7), start));
    assert!(c.confirm(&app_address(100), start + Duration::from_millis(60)));
}

#[test]
fn should_still_focus_when_the_raise_fails_after_the_app_activated() {
    use std::cell::RefCell;
    let calls = RefCell::new(Vec::new());
    let raise_fails = |pid: i32, marker: &str| {
        calls.borrow_mut().push(format!("raise {pid} {marker}"));
        Err(std::io::Error::other("no such window"))
    };
    let activate = |pid: i32| {
        calls.borrow_mut().push(format!("activate {pid}"));
        Ok(())
    };
    assert!(switchboard::wm::focus_with("ax:100:[sbw:100:1]", activate, raise_fails).is_ok());
    assert_eq!(*calls.borrow(), ["raise 100 [sbw:100:1]", "activate 100"]);
    let activate_fails = |_: i32| Err(std::io::Error::other("no app"));
    assert!(
        switchboard::wm::focus_with("ax:100:[sbw:100:1]", activate_fails, |_, _| Ok(
            switchboard::wm::Raised::InPlace
        ))
        .is_err()
    );
    assert!(
        switchboard::wm::focus_with("pid:100", activate, |_, _| Err(std::io::Error::other(
            "unused"
        )))
        .is_ok()
    );
}

// claude 40 under zsh 30 under login 20 under the terminal app 10, under launchd.
fn session_parent(pid: i32) -> Option<i32> {
    match pid {
        40 => Some(30),
        30 => Some(20),
        20 => Some(10),
        10 => Some(1),
        _ => None,
    }
}

#[test]
fn should_activate_the_terminal_app_when_a_session_has_no_route() {
    use std::cell::RefCell;
    let tried = RefCell::new(Vec::new());
    let activate = |pid: i32| {
        tried.borrow_mut().push(pid);
        if pid == 10 {
            Ok(())
        } else {
            Err(std::io::Error::other("not an app"))
        }
    };
    assert_eq!(
        switchboard::wm::activate_owner(40, session_parent, activate).unwrap(),
        10
    );
    assert_eq!(*tried.borrow(), [40, 30, 20, 10]);
}

#[test]
fn should_fail_without_activating_launchd_when_no_ancestor_is_an_app() {
    use std::cell::RefCell;
    let tried = RefCell::new(Vec::new());
    let activate = |pid: i32| {
        tried.borrow_mut().push(pid);
        Err(std::io::Error::other("not an app"))
    };
    assert!(switchboard::wm::activate_owner(40, session_parent, activate).is_err());
    assert_eq!(*tried.borrow(), [40, 30, 20, 10]);
    assert!(switchboard::wm::activate_owner(0, session_parent, |_| Ok(())).is_err());
}

#[test]
fn should_stop_when_the_parent_chain_loops() {
    let looping = |pid: i32| Some(if pid == 50 { 60 } else { 50 });
    let calls = std::cell::Cell::new(0);
    let activate = |_: i32| {
        calls.set(calls.get() + 1);
        Err(std::io::Error::other("not an app"))
    };
    assert!(switchboard::wm::activate_owner(50, looping, activate).is_err());
    assert!(calls.get() <= 32);
}

#[cfg(target_os = "linux")]
#[test]
fn should_not_be_app_level_when_the_wm_is_a_linux_desktop() {
    use switchboard::wm::Wm;
    assert!(
        ![Wm::Hyprland, Wm::I3, Wm::X11]
            .iter()
            .any(|wm| wm.focus_strategy().is_app_level())
    );
}

#[test]
fn should_not_need_a_window_raise_when_the_wm_is_not_app_granular() {
    let app_window = |pid: i32| Window {
        address: app_address(pid),
        pid,
        class: "wezterm".into(),
        title: String::new(),
        tag: Some(format!("[sbw:{pid}:*]")),
        workspace: 0,
        at: (0, 0),
        focused: false,
    };
    let panes = parse_wezterm_panes(
        &json!([
            {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
            {"tty_name":"/dev/null", "pane_id":2, "window_id":1}
        ]),
        Some(100),
        None,
        None,
    );
    let routes = join(&panes, &[app_window(100)]);
    let route = routes.values().next().unwrap();
    assert!(multi_window(true, &routes, route));
    assert!(!multi_window(false, &routes, route));
}
