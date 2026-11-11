use switchboard::{
    nav::{Confirmations, Pending, gui_windows, join, multi_window, raise_tty},
    terminal::{WindowHint, parse_wezterm_panes},
    wm::{Wm, app_address, macos_windows, parse_app_address},
};
use serde_json::json;
use std::{path::PathBuf, time::{Duration, Instant}};

fn socket_dir(name: &str, sockets: &[&str]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-macos-nav-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for socket in sockets {
        std::fs::write(dir.join(socket), b"").unwrap();
    }
    dir
}

#[test]
fn should_list_a_window_per_live_gui_when_sockets_exist() {
    let dir = socket_dir("live", &["gui-sock-300", "gui-sock-100", "gui-sock-200", "gui-sock-999", "mux-sock", "gui-sock-x", "gui-sock-0"]);
    let windows = macos_windows(&dir, Some(200), |pid| pid != 999);
    let addresses: Vec<&str> = windows.iter().map(|w| w.address.as_str()).collect();
    assert_eq!(addresses, ["pid:100", "pid:200", "pid:300"]);
    assert_eq!(windows.iter().map(|w| w.focused).collect::<Vec<_>>(), [false, true, false]);
    assert!(windows.iter().all(|w| w.class == "wezterm" && w.workspace == 0));
    assert_eq!(windows[1].pid, 200);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_list_no_window_when_the_socket_dir_is_missing() {
    let dir = std::env::temp_dir().join("switchboard-macos-nav-missing-dir");
    assert!(macos_windows(&dir, None, |_| true).is_empty());
}

#[test]
fn should_focus_no_window_when_the_frontmost_app_is_not_wezterm() {
    let dir = socket_dir("front", &["gui-sock-100"]);
    assert!(macos_windows(&dir, Some(7), |_| true).iter().all(|w| !w.focused));
    assert!(macos_windows(&dir, None, |_| true).iter().all(|w| !w.focused));
    std::fs::remove_dir_all(dir).unwrap();
}

fn pinned(gui: i32, panes: serde_json::Value) -> Vec<switchboard::terminal::Pane> {
    parse_wezterm_panes(&panes, Some(i64::from(gui)), None, None)
}

#[test]
fn should_join_a_pane_to_its_own_gui_window_when_the_wm_is_app_granular() {
    let dir = socket_dir("join", &["gui-sock-100", "gui-sock-200"]);
    let windows = macos_windows(&dir, Some(100), |_| true);
    let panes = pinned(200, json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]));
    assert_eq!(panes[0].window, WindowHint::Tag("[sbw:200:0]".into()));
    let routes = join(&panes, &windows);
    assert_eq!(routes.len(), 1);
    let route = routes.values().next().unwrap();
    assert_eq!(route.window.address, "pid:200");
    assert!(!route.window.focused && !route.focused());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_join_nothing_when_the_pane_gui_has_no_window() {
    let dir = socket_dir("nojoin", &["gui-sock-100"]);
    let windows = macos_windows(&dir, None, |_| true);
    let panes = pinned(200, json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]));
    assert!(join(&panes, &windows).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_report_a_focused_route_when_the_gui_is_frontmost_and_the_pane_active() {
    let dir = socket_dir("focused", &["gui-sock-100"]);
    let windows = macos_windows(&dir, Some(100), |_| true);
    let panes = parse_wezterm_panes(&json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]), Some(100), None, Some(3));
    assert!(join(&panes, &windows).values().next().unwrap().focused());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_keep_the_title_tag_when_the_wm_is_not_app_granular() {
    let panes = parse_wezterm_panes(&json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":4}]), Some(100), None, None);
    assert_eq!(panes[0].window, WindowHint::Tag("[sbw:100:4]".into()));
    assert!(!Wm::Hyprland.app_granular() && !Wm::None.app_granular() && Wm::MacOS.app_granular());
}

#[test]
fn should_count_the_mux_windows_of_one_gui_when_panes_span_windows() {
    let dir = socket_dir("count", &["gui-sock-100", "gui-sock-200"]);
    let windows = macos_windows(&dir, None, |_| true);
    let mut panes = pinned(100, json!([
        {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
        {"tty_name":"/dev/null", "pane_id":2, "window_id":1},
        {"tty_name":"/dev/zero", "pane_id":3, "window_id":1}
    ]));
    panes.extend(pinned(200, json!([{"tty_name":"/dev/random", "pane_id":1, "window_id":0}])));
    let routes = join(&panes, &windows);
    assert_eq!(gui_windows(&routes, 100), 2);
    assert_eq!(gui_windows(&routes, 200), 1);
    assert_eq!(gui_windows(&routes, 300), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_round_trip_an_app_address_when_it_is_formatted_and_parsed() {
    for pid in [1, 4242, i32::MAX] {
        assert_eq!(parse_app_address(&app_address(pid)), Some(pid));
    }
}

#[test]
fn should_reject_an_app_address_when_it_is_malformed() {
    for bad in ["", "pid:", "pid:0", "pid:-5", "pid:+5", "pid:1 2", "pid:12; rm", "0x1f", "10", "pid:99999999999", "PID:5"] {
        assert_eq!(parse_app_address(bad), None, "{bad}");
    }
}

#[test]
fn should_confirm_when_the_active_address_becomes_the_target_gui() {
    let start = Instant::now();
    let mut c = Confirmations::default();
    c.begin(Pending::new(app_address(100), 42, 900, start), Some(&app_address(7)), start);
    assert!(!c.confirm(&app_address(7), start));
    assert!(c.confirm(&app_address(100), start + Duration::from_millis(120)));
    assert_eq!(c.samples[0]["verified_us"], 120_000);
    assert_eq!(c.failures, 0);
}

#[test]
fn should_confirm_at_once_when_the_target_gui_is_already_frontmost() {
    let start = Instant::now();
    let mut c = Confirmations::default();
    c.begin(Pending::new(app_address(100), 42, 900, start), Some("pid:100"), start);
    assert_eq!(c.samples.len(), 1);
    assert!(c.deadline().is_none());
}

#[test]
fn should_fail_to_focus_when_the_address_is_not_an_app_address() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    for bad in ["0x1", "pid:", "pid:1;2"] {
        assert!(rt.block_on(Wm::MacOS.focus(bad)).is_err(), "{bad}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn should_report_a_positive_frontmost_pid_when_a_gui_session_exists() {
    let Some(pid) = switchboard::sys::frontmost_pid() else {
        eprintln!("no on-screen window: skipped");
        return;
    };
    assert!(pid > 0);
}

#[cfg(target_os = "macos")]
#[test]
fn should_fail_to_activate_when_the_pid_is_not_an_application() {
    assert!(switchboard::sys::activate_app(i32::MAX).is_err());
}

fn two_window_routes(name: &str) -> std::collections::HashMap<i32, switchboard::nav::Route> {
    let dir = socket_dir(name, &["gui-sock-100"]);
    let windows = macos_windows(&dir, None, |_| true);
    std::fs::remove_dir_all(dir).unwrap();
    join(&pinned(100, json!([
        {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
        {"tty_name":"/dev/null", "pane_id":2, "window_id":1}
    ])), &windows)
}

#[test]
fn should_need_a_window_raise_when_an_app_granular_gui_has_several_windows() {
    let routes = two_window_routes("multi");
    let route = routes.values().next().unwrap();
    assert!(multi_window(Wm::MacOS, &routes, route));
}

#[test]
fn should_not_need_a_window_raise_when_the_wm_is_not_app_granular() {
    let routes = two_window_routes("linux");
    let route = routes.values().next().unwrap();
    assert!(!multi_window(Wm::Hyprland, &routes, route));
    assert!(!multi_window(Wm::None, &routes, route));
}

#[test]
fn should_not_need_a_window_raise_when_the_gui_has_one_window() {
    let dir = socket_dir("single", &["gui-sock-100"]);
    let windows = macos_windows(&dir, None, |_| true);
    std::fs::remove_dir_all(dir).unwrap();
    let routes = join(&pinned(100, json!([
        {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
        {"tty_name":"/dev/null", "pane_id":2, "window_id":0}
    ])), &windows);
    assert_eq!(gui_windows(&routes, 100), 1);
    assert!(!multi_window(Wm::MacOS, &routes, routes.values().next().unwrap()));
}

#[test]
fn should_write_the_raise_request_to_the_wezterm_pane_tty_only_when_it_is_needed() {
    let routes = two_window_routes("tty");
    let route = routes.values().next().unwrap();
    assert_eq!(raise_tty(route, false), None);
    assert_eq!(raise_tty(route, true), Some(route.pane().tty));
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
fn should_not_join_a_pane_when_a_window_claims_a_gui_it_does_not_own() {
    let dir = socket_dir("claim", &["gui-sock-300"]);
    let mut windows = macos_windows(&dir, None, |_| true);
    std::fs::remove_dir_all(dir).unwrap();
    windows[0].tag = Some("[sbw:200:*]".into());
    let panes = pinned(200, json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]));
    assert!(join(&panes, &windows).is_empty());
}
