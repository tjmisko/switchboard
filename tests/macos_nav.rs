use switchboard::{
    nav::{Confirmations, Pending, gui_windows, join, multi_window, raise_tty},
    terminal::{WindowHint, parse_wezterm_panes},
    sys::AxWindow,
    wm::{Window, Wm, app_address, ax_address, addresses_agree, focused_address, parse_app_address, parse_ax_address, title_marker, wezterm_gui_windows},
};
use serde_json::json;
use std::{path::{Path, PathBuf}, time::{Duration, Instant}};

fn socket_dir(name: &str, sockets: &[&str]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-macos-nav-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for socket in sockets {
        std::fs::write(dir.join(socket), b"").unwrap();
    }
    dir
}

/// One app-level window per live GUI: what Accessibility leaves when it lists nothing.
fn app_windows(dir: &Path, frontmost: Option<i32>, alive: impl Fn(i32) -> bool) -> Vec<Window> {
    wezterm_gui_windows(dir, frontmost, alive, |_| Vec::new())
}

#[test]
fn should_list_a_window_per_live_gui_when_sockets_exist() {
    let dir = socket_dir("live", &["gui-sock-300", "gui-sock-100", "gui-sock-200", "gui-sock-999", "mux-sock", "gui-sock-x", "gui-sock-0"]);
    let windows = app_windows(&dir, Some(200), |pid| pid != 999);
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
    assert!(app_windows(&dir, None, |_| true).is_empty());
}

#[test]
fn should_focus_no_window_when_the_frontmost_app_is_not_wezterm() {
    let dir = socket_dir("front", &["gui-sock-100"]);
    assert!(app_windows(&dir, Some(7), |_| true).iter().all(|w| !w.focused));
    assert!(app_windows(&dir, None, |_| true).iter().all(|w| !w.focused));
    std::fs::remove_dir_all(dir).unwrap();
}

fn pinned(gui: i32, panes: serde_json::Value) -> Vec<switchboard::terminal::Pane> {
    parse_wezterm_panes(&panes, Some(i64::from(gui)), None, None)
}

#[test]
fn should_join_a_pane_to_its_own_gui_window_when_the_wm_is_app_granular() {
    let dir = socket_dir("join", &["gui-sock-100", "gui-sock-200"]);
    let windows = app_windows(&dir, Some(100), |_| true);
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
    let windows = app_windows(&dir, None, |_| true);
    let panes = pinned(200, json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]));
    assert!(join(&panes, &windows).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_report_a_focused_route_when_the_gui_is_frontmost_and_the_pane_active() {
    let dir = socket_dir("focused", &["gui-sock-100"]);
    let windows = app_windows(&dir, Some(100), |_| true);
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
    let windows = app_windows(&dir, None, |_| true);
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
    let windows = app_windows(&dir, None, |_| true);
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
    let windows = app_windows(&dir, None, |_| true);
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
    let mut windows = app_windows(&dir, None, |_| true);
    std::fs::remove_dir_all(dir).unwrap();
    windows[0].tag = Some("[sbw:200:*]".into());
    let panes = pinned(200, json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]));
    assert!(join(&panes, &windows).is_empty());
}

fn ax(title: &str, focused: bool, main: bool) -> AxWindow {
    AxWindow { title: title.into(), focused, main }
}

/// GUI 100 with two marked windows (0 and 1) and one unmarked, front-most unless said otherwise.
fn ax_windows(frontmost: Option<i32>, listed: Vec<AxWindow>) -> Vec<switchboard::wm::Window> {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = socket_dir(&format!("ax{}", COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)), &["gui-sock-100"]);
    let windows = wezterm_gui_windows(&dir, frontmost, |_| true, move |_| listed.clone());
    std::fs::remove_dir_all(dir).unwrap();
    windows
}

fn two_marked() -> Vec<AxWindow> {
    vec![ax("working [sbp:0] [sbw:100:0]", false, true), ax("sleep [sbw:100:1]", true, false), ax("scratch", false, false)]
}

#[test]
fn should_read_the_trailing_marker_when_a_title_carries_one() {
    assert_eq!(title_marker("◑ Switchboard macOS support [sbp:0] [sbw:67353:0]"), Some("[sbw:67353:0]"));
    assert_eq!(title_marker("[sbw:1:22]  "), Some("[sbw:1:22]"));
    for bad in ["", "bash", "x [sbw:1:2] y", "[sbw:*:2]", "[sbw:1:]", "[sbw::2]", "[sbw:1:2", "[sbw:a:2]", "[sbw:1:2:3]"] {
        assert_eq!(title_marker(bad), None, "{bad}");
    }
}

#[test]
fn should_round_trip_an_ax_address_when_it_is_formatted_and_parsed() {
    for pid in [1, 67353, i32::MAX] {
        let address = ax_address(pid, "[sbw:67353:5]");
        assert_eq!(parse_ax_address(&address), Some((pid, "[sbw:67353:5]")));
    }
    for bad in ["", "ax:", "ax:5", "ax:5:", "ax:0:[x]", "ax:-1:[x]", "ax:a:[x]", "pid:5", "ax::[x]", "AX:5:[x]"] {
        assert_eq!(parse_ax_address(bad), None, "{bad}");
    }
}

#[test]
fn should_list_a_window_per_marked_ax_window_when_accessibility_answers() {
    let windows = ax_windows(Some(100), two_marked());
    let addresses: Vec<&str> = windows.iter().map(|w| w.address.as_str()).collect();
    assert_eq!(addresses, ["ax:100:[sbw:100:0]", "ax:100:[sbw:100:1]", "pid:100"]);
    assert_eq!(windows[1].title, "sleep [sbw:100:1]");
    assert_eq!(windows[1].tag.as_deref(), Some("[sbw:100:1]"));
    assert_eq!(windows.iter().map(|w| w.focused).collect::<Vec<_>>(), [false, true, false]);
}

#[test]
fn should_focus_the_main_window_when_no_ax_window_is_focused() {
    let windows = ax_windows(Some(100), vec![ax("a [sbw:100:0]", false, true), ax("b [sbw:100:1]", false, false)]);
    assert_eq!(windows.iter().map(|w| w.focused).collect::<Vec<_>>(), [true, false, false]);
}

#[test]
fn should_focus_no_ax_window_when_the_gui_is_not_frontmost() {
    assert!(ax_windows(Some(7), two_marked()).iter().all(|w| !w.focused));
}

#[test]
fn should_focus_the_app_window_when_the_focused_ax_window_has_no_marker() {
    let windows = ax_windows(Some(100), vec![ax("a [sbw:100:0]", false, false), ax("scratch", true, false)]);
    assert_eq!(windows.iter().map(|w| w.focused).collect::<Vec<_>>(), [false, true]);
}

#[test]
fn should_name_the_focused_window_when_the_front_app_has_a_marked_focused_window() {
    assert_eq!(focused_address(100, Some("sleep [sbw:100:1]")), "ax:100:[sbw:100:1]");
    assert_eq!(focused_address(100, Some("sleep [sbw:100:1]  ")), "ax:100:[sbw:100:1]");
    assert_eq!(focused_address(100, Some("scratch")), "pid:100");
    assert_eq!(focused_address(100, None), "pid:100");
}

#[test]
fn should_join_each_pane_to_its_own_window_when_one_gui_has_two_marked_windows() {
    let windows = ax_windows(Some(100), two_marked());
    let panes = parse_wezterm_panes(
        &json!([
            {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
            {"tty_name":"/dev/null", "pane_id":2, "window_id":1}
        ]),
        Some(100),
        None,
        Some(2),
    );
    let routes = join(&panes, &windows);
    let address = |tty: i32| routes[&tty].window.address.as_str();
    assert_eq!(address(panes[0].tty), "ax:100:[sbw:100:0]");
    assert_eq!(address(panes[1].tty), "ax:100:[sbw:100:1]");
    assert!(!routes[&panes[0].tty].focused());
    assert!(routes[&panes[1].tty].focused());
}

#[test]
fn should_join_a_pane_to_the_app_window_when_accessibility_does_not_list_its_window() {
    let windows = ax_windows(Some(100), two_marked());
    let panes = pinned(100, json!([{"tty_name":"/dev/tty", "pane_id":9, "window_id":7}]));
    let routes = join(&panes, &windows);
    assert_eq!(routes[&panes[0].tty].window.address, "pid:100");
}

#[test]
fn should_fall_back_to_app_windows_when_accessibility_lists_nothing_or_no_markers() {
    let panes = pinned(100, json!([{"tty_name":"/dev/tty", "pane_id":1, "window_id":0}]));
    for listed in [vec![], vec![ax("bash", true, true)]] {
        let windows = ax_windows(Some(100), listed);
        assert_eq!(windows.len(), 1);
        let routes = join(&panes, &windows);
        assert_eq!(routes[&panes[0].tty].window.address, "pid:100");
        assert!(windows[0].focused);
    }
}

#[test]
fn should_not_need_a_window_raise_when_the_route_names_an_ax_window() {
    let windows = ax_windows(None, two_marked());
    let panes = pinned(100, json!([
        {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
        {"tty_name":"/dev/null", "pane_id":2, "window_id":1}
    ]));
    let routes = join(&panes, &windows);
    assert_eq!(gui_windows(&routes, 100), 2);
    assert!(routes.values().all(|route| !multi_window(Wm::MacOS, &routes, route)));
}

#[test]
fn should_confirm_only_the_target_window_when_two_windows_share_a_gui() {
    let start = Instant::now();
    let (a, b) = (ax_address(100, "[sbw:100:0]"), ax_address(100, "[sbw:100:1]"));
    let mut c = Confirmations::default();
    c.begin(Pending::new(b.clone(), 42, 900, start), Some(&a), start);
    assert!(!c.confirm(&a, start));
    assert!(c.confirm(&b, start + Duration::from_millis(80)));
    assert_eq!(c.samples[0]["verified_us"], 80_000);
}

#[test]
fn should_fail_to_focus_when_an_ax_address_is_malformed() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    for bad in ["ax:", "ax:5:", "ax:x:[sbw:1:1]"] {
        assert!(rt.block_on(Wm::MacOS.focus(bad)).is_err(), "{bad}");
    }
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
    c.begin(Pending::new(app_address(100), 42, 900, start), Some(&app_address(7)), start);
    assert!(c.confirm(&ax_address(100, "[sbw:100:3]"), start + Duration::from_millis(60)));
    let mut c = Confirmations::default();
    c.begin(Pending::new(app_address(100), 42, 900, start), Some(&ax_address(100, "[sbw:100:3]")), start);
    assert_eq!(c.samples.len(), 1);
}

#[test]
fn should_confirm_a_window_focus_when_the_focused_window_has_no_marker() {
    let start = Instant::now();
    let mut c = Confirmations::default();
    c.begin(Pending::new(ax_address(100, "[sbw:100:3]"), 42, 900, start), Some(&app_address(7)), start);
    assert!(!c.confirm(&app_address(7), start));
    assert!(c.confirm(&app_address(100), start + Duration::from_millis(60)));
}

#[test]
fn should_use_the_app_level_route_when_the_active_ax_window_has_no_route_of_its_own() {
    let windows = ax_windows(Some(100), vec![ax("a [sbw:100:0]", true, true)]);
    let panes = pinned(100, json!([{"tty_name":"/dev/tty", "pane_id":9, "window_id":7}]));
    let routes = join(&panes, &windows);
    let tty = panes[0].tty;
    assert_eq!(switchboard::nav::route_for_address(&routes, Some("ax:100:[sbw:100:0]"), None), Some(tty));
    assert_eq!(switchboard::nav::route_for_address(&routes, Some("ax:200:[sbw:200:0]"), None), None);
}

#[test]
fn should_join_a_pane_to_the_app_window_when_two_ax_windows_share_a_marker() {
    let windows = ax_windows(None, vec![ax("a [sbw:100:0]", false, false), ax("b [sbw:100:0]", false, false)]);
    let panes = pinned(100, json!([{"tty_name":"/dev/tty", "pane_id":1, "window_id":0}]));
    let routes = join(&panes, &windows);
    assert_eq!(routes[&panes[0].tty].window.address, "pid:100");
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
    assert!(switchboard::wm::focus_with("ax:100:[sbw:100:1]", activate_fails, |_, _| Ok(switchboard::wm::Raised::InPlace)).is_err());
    assert!(switchboard::wm::focus_with("pid:100", activate, |_, _| Err(std::io::Error::other("unused"))).is_ok());
}
