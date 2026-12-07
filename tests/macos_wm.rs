#![cfg(target_os = "macos")]
mod common;

use serde_json::json;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use switchboard::{
    nav::{gui_windows, multi_window, raise_tty},
    route::{Marker, WindowHint, join},
    sys::macos::{AxWindow, WindowPlace},
    terminal::{marked_apps, parse_wezterm_panes},
    wm::{Window, Wm, other_space_windows, place_windows, remember_window_ids, terminal_windows},
};

fn socket_dir(name: &str, sockets: &[&str]) -> PathBuf {
    let dir = common::scratch(format!(
        "switchboard-macos-nav-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for socket in sockets {
        std::fs::write(dir.join(socket), b"").unwrap();
    }
    dir
}

/// One app-level window per live GUI: what Accessibility leaves when it lists nothing.
fn app_windows(dir: &Path, frontmost: Option<i32>, alive: impl Fn(i32) -> bool) -> Vec<Window> {
    terminal_windows(&marked_apps(dir, alive), frontmost, |_| Vec::new())
}

#[test]
fn should_list_a_window_per_live_gui_when_sockets_exist() {
    let dir = socket_dir(
        "live",
        &[
            "gui-sock-300",
            "gui-sock-100",
            "gui-sock-200",
            "gui-sock-999",
            "mux-sock",
            "gui-sock-x",
            "gui-sock-0",
        ],
    );
    let windows = app_windows(&dir, Some(200), |pid| pid != 999);
    let addresses: Vec<&str> = windows.iter().map(|w| w.address.as_str()).collect();
    assert_eq!(addresses, ["pid:100", "pid:200", "pid:300"]);
    assert_eq!(
        windows.iter().map(|w| w.focused).collect::<Vec<_>>(),
        [false, true, false]
    );
    assert!(
        windows
            .iter()
            .all(|w| w.class == "wezterm" && w.workspace == 0)
    );
    assert_eq!(windows[1].pid, 200);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_list_no_window_when_the_socket_dir_is_missing() {
    let dir = common::scratch("switchboard-macos-nav-missing-dir");
    assert!(app_windows(&dir, None, |_| true).is_empty());
}

#[test]
fn should_focus_no_window_when_the_frontmost_app_is_not_wezterm() {
    let dir = socket_dir("front", &["gui-sock-100"]);
    assert!(
        app_windows(&dir, Some(7), |_| true)
            .iter()
            .all(|w| !w.focused)
    );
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
    let panes = pinned(
        200,
        json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]),
    );
    assert_eq!(
        panes[0].window,
        WindowHint::Marker(Marker {
            gui: Some(200),
            window: Some(0)
        })
    );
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
    let panes = pinned(
        200,
        json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]),
    );
    assert!(join(&panes, &windows).is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_report_a_focused_route_when_the_gui_is_frontmost_and_the_pane_active() {
    let dir = socket_dir("focused", &["gui-sock-100"]);
    let windows = app_windows(&dir, Some(100), |_| true);
    let panes = parse_wezterm_panes(
        &json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]),
        Some(100),
        None,
        Some(3),
    );
    assert!(join(&panes, &windows).values().next().unwrap().focused());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_count_the_mux_windows_of_one_gui_when_panes_span_windows() {
    let dir = socket_dir("count", &["gui-sock-100", "gui-sock-200"]);
    let windows = app_windows(&dir, None, |_| true);
    let mut panes = pinned(
        100,
        json!([
            {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
            {"tty_name":"/dev/null", "pane_id":2, "window_id":1},
            {"tty_name":"/dev/zero", "pane_id":3, "window_id":1}
        ]),
    );
    panes.extend(pinned(
        200,
        json!([{"tty_name":"/dev/random", "pane_id":1, "window_id":0}]),
    ));
    let routes = join(&panes, &windows);
    assert_eq!(gui_windows(&routes, 100), 2);
    assert_eq!(gui_windows(&routes, 200), 1);
    assert_eq!(gui_windows(&routes, 300), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_fail_to_focus_when_the_address_is_not_an_app_address() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    for bad in ["0x1", "pid:", "pid:1;2"] {
        assert!(rt.block_on(Wm::Accessibility.focus(bad)).is_err(), "{bad}");
    }
}

#[cfg(target_os = "macos")]
#[test]
fn should_report_a_positive_frontmost_pid_when_a_gui_session_exists() {
    let Some(pid) = switchboard::sys::macos::frontmost_pid() else {
        eprintln!("no on-screen window: skipped");
        return;
    };
    assert!(pid > 0);
}

#[cfg(target_os = "macos")]
#[test]
fn should_fail_to_activate_when_the_pid_is_not_an_application() {
    assert!(switchboard::sys::macos::activate_app(i32::MAX).is_err());
}

fn two_window_routes(
    name: &str,
) -> std::collections::HashMap<switchboard::model::location::Location, switchboard::route::Route> {
    let dir = socket_dir(name, &["gui-sock-100"]);
    let windows = app_windows(&dir, None, |_| true);
    std::fs::remove_dir_all(dir).unwrap();
    join(
        &pinned(
            100,
            json!([
                {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
                {"tty_name":"/dev/null", "pane_id":2, "window_id":1}
            ]),
        ),
        &windows,
    )
}

#[test]
fn should_need_a_window_raise_when_an_app_granular_gui_has_several_windows() {
    let routes = two_window_routes("multi");
    let route = routes.values().next().unwrap();
    assert!(multi_window(true, &routes, route));
}

#[test]
fn should_not_need_a_window_raise_when_the_gui_has_one_window() {
    let dir = socket_dir("single", &["gui-sock-100"]);
    let windows = app_windows(&dir, None, |_| true);
    std::fs::remove_dir_all(dir).unwrap();
    let routes = join(
        &pinned(
            100,
            json!([
                {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
                {"tty_name":"/dev/null", "pane_id":2, "window_id":0}
            ]),
        ),
        &windows,
    );
    assert_eq!(gui_windows(&routes, 100), 1);
    assert!(!multi_window(
        true,
        &routes,
        routes.values().next().unwrap()
    ));
}

#[test]
fn should_write_the_raise_request_to_the_wezterm_pane_tty_only_when_it_is_needed() {
    let routes = two_window_routes("tty");
    let route = routes.values().next().unwrap();
    assert_eq!(raise_tty(route, false), None);
    assert_eq!(raise_tty(route, true), Some(route.pane().tty));
}

#[test]
fn should_not_join_a_pane_when_a_window_claims_a_gui_it_does_not_own() {
    let dir = socket_dir("claim", &["gui-sock-300"]);
    let mut windows = app_windows(&dir, None, |_| true);
    std::fs::remove_dir_all(dir).unwrap();
    windows[0].tag = Some("[sbw:200:*]".into());
    let panes = pinned(
        200,
        json!([{"tty_name":"/dev/tty", "pane_id":3, "window_id":0}]),
    );
    assert!(join(&panes, &windows).is_empty());
}

fn ax(title: &str, focused: bool, main: bool) -> AxWindow {
    AxWindow {
        title: title.into(),
        focused,
        main,
        id: None,
    }
}

/// GUI 100 with two marked windows (0 and 1) and one unmarked, front-most unless said otherwise.
fn ax_windows(frontmost: Option<i32>, listed: Vec<AxWindow>) -> Vec<switchboard::wm::Window> {
    static COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = socket_dir(
        &format!(
            "ax{}",
            COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ),
        &["gui-sock-100"],
    );
    let windows = terminal_windows(&marked_apps(&dir, |_| true), frontmost, move |_| {
        listed.clone()
    });
    std::fs::remove_dir_all(dir).unwrap();
    windows
}

fn two_marked() -> Vec<AxWindow> {
    vec![
        ax("working [sbp:0] [sbw:100:0]", false, true),
        ax("sleep [sbw:100:1]", true, false),
        ax("scratch", false, false),
    ]
}

#[test]
fn should_list_a_window_per_marked_ax_window_when_accessibility_answers() {
    let windows = ax_windows(Some(100), two_marked());
    let addresses: Vec<&str> = windows.iter().map(|w| w.address.as_str()).collect();
    assert_eq!(
        addresses,
        ["ax:100:[sbw:100:0]", "ax:100:[sbw:100:1]", "pid:100"]
    );
    assert_eq!(windows[1].title, "sleep [sbw:100:1]");
    assert_eq!(windows[1].tag.as_deref(), Some("[sbw:100:1]"));
    assert_eq!(
        windows.iter().map(|w| w.focused).collect::<Vec<_>>(),
        [false, true, false]
    );
}

#[test]
fn should_focus_the_main_window_when_no_ax_window_is_focused() {
    let windows = ax_windows(
        Some(100),
        vec![
            ax("a [sbw:100:0]", false, true),
            ax("b [sbw:100:1]", false, false),
        ],
    );
    assert_eq!(
        windows.iter().map(|w| w.focused).collect::<Vec<_>>(),
        [true, false, false]
    );
}

#[test]
fn should_focus_no_ax_window_when_the_gui_is_not_frontmost() {
    assert!(ax_windows(Some(7), two_marked()).iter().all(|w| !w.focused));
}

#[test]
fn should_focus_the_app_window_when_the_focused_ax_window_has_no_marker() {
    let windows = ax_windows(
        Some(100),
        vec![
            ax("a [sbw:100:0]", false, false),
            ax("scratch", true, false),
        ],
    );
    assert_eq!(
        windows.iter().map(|w| w.focused).collect::<Vec<_>>(),
        [false, true]
    );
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
    let address =
        |tty: switchboard::model::location::Location| routes[&tty].window.address.as_str();
    assert_eq!(address(panes[0].location()), "ax:100:[sbw:100:0]");
    assert_eq!(address(panes[1].location()), "ax:100:[sbw:100:1]");
    assert!(!routes[&panes[0].location()].focused());
    assert!(routes[&panes[1].location()].focused());
}

#[test]
fn should_join_a_pane_to_the_app_window_when_accessibility_does_not_list_its_window() {
    let windows = ax_windows(Some(100), two_marked());
    let panes = pinned(
        100,
        json!([{"tty_name":"/dev/tty", "pane_id":9, "window_id":7}]),
    );
    let routes = join(&panes, &windows);
    assert_eq!(routes[&panes[0].location()].window.address, "pid:100");
}

#[test]
fn should_fall_back_to_app_windows_when_accessibility_lists_nothing_or_no_markers() {
    let panes = pinned(
        100,
        json!([{"tty_name":"/dev/tty", "pane_id":1, "window_id":0}]),
    );
    for listed in [vec![], vec![ax("bash", true, true)]] {
        let windows = ax_windows(Some(100), listed);
        assert_eq!(windows.len(), 1);
        let routes = join(&panes, &windows);
        assert_eq!(routes[&panes[0].location()].window.address, "pid:100");
        assert!(windows[0].focused);
    }
}

#[test]
fn should_not_need_a_window_raise_when_the_route_names_an_ax_window() {
    let windows = ax_windows(None, two_marked());
    let panes = pinned(
        100,
        json!([
            {"tty_name":"/dev/tty", "pane_id":1, "window_id":0},
            {"tty_name":"/dev/null", "pane_id":2, "window_id":1}
        ]),
    );
    let routes = join(&panes, &windows);
    assert_eq!(gui_windows(&routes, 100), 2);
    assert!(
        routes
            .values()
            .all(|route| !multi_window(true, &routes, route))
    );
}

#[test]
fn should_fail_to_focus_when_an_ax_address_is_malformed() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    for bad in ["ax:", "ax:5:", "ax:x:[sbw:1:1]"] {
        assert!(rt.block_on(Wm::Accessibility.focus(bad)).is_err(), "{bad}");
    }
}

#[test]
fn should_use_the_app_level_route_when_the_active_ax_window_has_no_route_of_its_own() {
    let windows = ax_windows(Some(100), vec![ax("a [sbw:100:0]", true, true)]);
    let panes = pinned(
        100,
        json!([{"tty_name":"/dev/tty", "pane_id":9, "window_id":7}]),
    );
    let routes = join(&panes, &windows);
    let tty = panes[0].location();
    assert_eq!(
        switchboard::nav::route_for_address(&routes, Some("ax:100:[sbw:100:0]"), None),
        Some(tty)
    );
    assert_eq!(
        switchboard::nav::route_for_address(&routes, Some("ax:200:[sbw:200:0]"), None),
        None
    );
}

#[test]
fn should_join_a_pane_to_the_app_window_when_two_ax_windows_share_a_marker() {
    let windows = ax_windows(
        None,
        vec![
            ax("a [sbw:100:0]", false, false),
            ax("b [sbw:100:0]", false, false),
        ],
    );
    let panes = pinned(
        100,
        json!([{"tty_name":"/dev/tty", "pane_id":1, "window_id":0}]),
    );
    let routes = join(&panes, &windows);
    assert_eq!(routes[&panes[0].location()].window.address, "pid:100");
}

#[test]
fn should_focus_per_app_when_the_wm_is_macos() {
    assert_eq!(
        Wm::Accessibility.focus_strategy(),
        switchboard::nav::focus::FocusStrategy::AppLevel
    );
}

#[test]
fn should_publish_macos_as_the_wm_name_when_the_backend_is_accessibility() {
    assert_eq!(Wm::Accessibility.name(), "macos");
    assert_eq!(switchboard::feed::capabilities()["wm"], "macos");
}

fn ax_unfocused(title: &str) -> AxWindow {
    AxWindow {
        title: title.into(),
        focused: false,
        main: false,
        id: None,
    }
}

fn titles(windows: &[AxWindow]) -> Vec<&str> {
    windows.iter().map(|w| w.title.as_str()).collect()
}

#[test]
fn should_add_menu_windows_when_accessibility_does_not_list_their_marker() {
    let listed = vec![ax_unfocused("here [sbw:1:0]")];
    let menu = vec![
        "here, retitled [sbw:1:0]".into(),
        "away [sbp:4] [sbw:1:14]".into(),
    ];
    let added = other_space_windows(&listed, menu);
    assert_eq!(titles(&added), ["away [sbp:4] [sbw:1:14]"]);
    assert!(added.iter().all(|w| !w.focused && !w.main));
}

#[test]
fn should_skip_menu_entries_when_they_carry_no_valid_marker() {
    let menu = vec![
        "Fill".into(),
        "".into(),
        "[sbw:1:]".into(),
        "x [sbw:a:2]".into(),
        "[sbw:1:2] trailing".into(),
    ];
    assert!(other_space_windows(&[], menu).is_empty());
}

#[test]
fn should_add_a_marker_once_when_the_menu_lists_it_twice() {
    let menu = vec!["a [sbw:1:3]".into(), "b [sbw:1:3]".into()];
    assert_eq!(titles(&other_space_windows(&[], menu)), ["a [sbw:1:3]"]);
}

#[test]
fn should_route_a_kitty_pane_on_macos_when_kitty_listen_on_is_set() {
    use switchboard::sys::{ProcState, Stat};
    use switchboard::terminal::{
        PaneHandle, Terminal, kitty_apps, kitty_sockets, parse_kitty_panes,
    };
    let stat = |pid, ppid, comm: &str| Stat {
        pid,
        ppid,
        tty: 0,
        starttime: 1,
        state: ProcState::Sleeping,
        comm: comm.into(),
    };
    let stats = [
        stat(500, 1, "kitty"),
        stat(501, 500, "zsh"),
        stat(100, 1, "wezterm-gui"),
    ];
    let environ = |pid| {
        (pid == 501).then(|| b"KITTY_WINDOW_ID=3\0KITTY_LISTEN_ON=unix:/tmp/kitty-500\0".to_vec())
    };
    let sockets = kitty_sockets(&stats, 500, environ, None);
    assert_eq!(sockets, [PathBuf::from("/tmp/kitty-500")]);
    let apps: Vec<_> = kitty_apps(&stats).collect();
    let windows = terminal_windows(&apps, Some(500), |_| Vec::new());
    assert!(Terminal::Kitty.asked(&windows, |_| false));
    let ls = json!([{"tabs": [{"id": 1, "windows": [{"id": 3, "pid": 501, "is_focused": true}]}]}]);
    let panes = parse_kitty_panes(&ls, 500, &sockets[0], &|pid| (pid == 501).then_some(7));
    let routes = join(&panes, &windows);
    let route = &routes[&panes[0].location()];
    assert_eq!(route.window.address, "pid:500");
    assert_eq!(
        route.pane().handle,
        PaneHandle::Kitty {
            socket: "/tmp/kitty-500".into(),
            window: 3
        }
    );
    assert!(route.focused());
}

#[test]
fn should_list_one_app_level_window_for_a_scripted_app_when_it_runs_beside_a_marked_app() {
    use switchboard::terminal::{AppWindows, TerminalApp};
    let apps = [
        TerminalApp {
            pid: 100,
            class: "wezterm",
            windows: AppWindows::Marked,
        },
        TerminalApp {
            pid: 500,
            class: "terminal",
            windows: AppWindows::Scripted,
        },
    ];
    let windows = terminal_windows(&apps, Some(500), |_| {
        vec![ax("a [sbw:100:0]", false, false)]
    });
    let addresses: Vec<&str> = windows.iter().map(|w| w.address.as_str()).collect();
    assert_eq!(addresses, ["ax:100:[sbw:100:0]", "pid:100", "pid:500"]);
    assert_eq!(
        windows.iter().map(|w| w.focused).collect::<Vec<_>>(),
        [false, false, true]
    );
}

fn marked_window(tag: &str) -> Window {
    Window {
        address: format!("ax:{tag}"),
        pid: 100,
        class: "wezterm".into(),
        title: format!("shell {tag}"),
        tag: Some(tag.into()),
        workspace: 0,
        at: (0, 0),
        focused: false,
    }
}

fn marker(tag: &str) -> Marker {
    Marker::parse(tag).unwrap()
}

fn with_id(title: &str, id: Option<u32>) -> AxWindow {
    AxWindow {
        id,
        ..ax_unfocused(title)
    }
}

#[test]
fn should_remember_ids_only_of_marked_windows_that_have_one() {
    let mut ids = HashMap::new();
    remember_window_ids(
        &mut ids,
        &[
            with_id("a [sbw:100:0]", Some(11)),
            with_id("unmarked", Some(12)),
            with_id("menu only [sbw:100:1]", None),
        ],
    );
    assert_eq!(ids, HashMap::from([(marker("[sbw:100:0]"), 11)]));
}

#[test]
fn should_update_the_id_when_a_marker_moves_to_another_window() {
    let mut ids = HashMap::from([(marker("[sbw:100:0]"), 11)]);
    remember_window_ids(&mut ids, &[with_id("a [sbw:100:0]", Some(42))]);
    assert_eq!(ids[&marker("[sbw:100:0]")], 42);
}

#[test]
fn should_place_windows_by_desktop_and_position_when_their_ids_are_known() {
    let mut windows = vec![marked_window("[sbw:100:0]"), marked_window("[sbw:100:1]")];
    let mut ids = HashMap::from([(marker("[sbw:100:0]"), 11), (marker("[sbw:100:1]"), 12)]);
    let mut asked = Vec::new();
    place_windows(&mut windows, &mut ids, |wanted| {
        asked = wanted.to_vec();
        HashMap::from([
            (
                11,
                WindowPlace {
                    desktop: 3,
                    at: (10, 20),
                },
            ),
            (
                12,
                WindowPlace {
                    desktop: 1,
                    at: (-5, 0),
                },
            ),
        ])
    });
    assert_eq!(asked, [11, 12]);
    assert_eq!((windows[0].workspace, windows[0].at), (3, (10, 20)));
    assert_eq!((windows[1].workspace, windows[1].at), (1, (-5, 0)));
}

#[test]
fn should_leave_a_window_unplaced_when_its_id_is_unknown_or_unlocated() {
    let mut windows = vec![marked_window("[sbw:100:0]"), marked_window("[sbw:100:1]")];
    let mut ids = HashMap::from([(marker("[sbw:100:1]"), 12)]);
    place_windows(&mut windows, &mut ids, |_| HashMap::new());
    assert_eq!((windows[0].workspace, windows[0].at), (0, (0, 0)));
    assert_eq!((windows[1].workspace, windows[1].at), (0, (0, 0)));
    assert!(
        ids.is_empty(),
        "an id the window server no longer knows is forgotten"
    );
}

#[test]
fn should_forget_ids_of_windows_that_are_no_longer_listed() {
    let mut windows = vec![marked_window("[sbw:100:0]")];
    let mut ids = HashMap::from([(marker("[sbw:100:0]"), 11), (marker("[sbw:100:9]"), 19)]);
    place_windows(&mut windows, &mut ids, |wanted| {
        assert_eq!(wanted, [11]);
        HashMap::from([(
            11,
            WindowPlace {
                desktop: 2,
                at: (0, 0),
            },
        )])
    });
    assert_eq!(ids, HashMap::from([(marker("[sbw:100:0]"), 11)]));
}

#[test]
fn should_never_place_the_app_level_window_when_placing_marked_windows() {
    let mut windows = vec![marked_window("[sbw:100:*]")];
    let mut ids = HashMap::new();
    let mut asked = None;
    place_windows(&mut windows, &mut ids, |wanted| {
        asked = Some(wanted.to_vec());
        HashMap::new()
    });
    assert_eq!(asked, Some(Vec::new()));
    assert_eq!(windows[0].workspace, 0);
}
