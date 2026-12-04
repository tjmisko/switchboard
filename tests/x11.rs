#![cfg(target_os = "linux")]
use serde_json::{Value, json};
use std::{path::Path, sync::Mutex};
use switchboard::{
    route::join,
    terminal::parse_wezterm_panes,
    wm::{
        Wm,
        x11::{active_window_message, parse_window_id, parse_windows},
    },
};

// Tests that touch DISPLAY run one at a time.
static LOCK: Mutex<()> = Mutex::new(());

fn fixture(path: &str) -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(path);
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

struct Display(
    Option<std::ffi::OsString>,
    #[allow(dead_code)] std::sync::MutexGuard<'static, ()>,
);

impl Display {
    fn set(value: Option<&str>) -> Display {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let saved = std::env::var_os("DISPLAY");
        // Safe: LOCK serializes every test in this binary that reads DISPLAY.
        unsafe {
            match value {
                Some(value) => std::env::set_var("DISPLAY", value),
                None => std::env::remove_var("DISPLAY"),
            }
        }
        Display(saved, guard)
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        // SAFETY: the LOCK guard in this struct drops after this body, so LOCK is still held.
        unsafe {
            match &self.0 {
                Some(value) => std::env::set_var("DISPLAY", value),
                None => std::env::remove_var("DISPLAY"),
            }
        }
    }
}

#[test]
fn should_parse_windows_when_given_captured_x11_properties() {
    let windows = parse_windows(&fixture("x11/windows.json"));
    assert_eq!(windows.len(), 3);
    assert_eq!(windows[0].address, "0x60001e");
    assert_eq!(windows[0].pid, 3187782);
    assert_eq!(windows[0].class, "Vncviewer");
    assert_eq!(windows[0].at, (8, 38));
    assert!(windows[0].focused);
    assert!(!windows[1].focused);
}

#[test]
fn should_number_workspaces_from_one_when_desktop_is_set() {
    let windows = parse_windows(&fixture("x11/windows.json"));
    assert_eq!(windows[1].workspace, 3);
}

#[test]
fn should_report_unknown_workspace_when_desktop_is_missing_or_sticky() {
    let windows = parse_windows(&fixture("x11/windows.json"));
    assert_eq!(windows[0].workspace, 0);
    assert_eq!(windows[2].workspace, 0);
    assert_eq!(windows[2].at, (-20, 0));
}

#[test]
fn should_skip_windows_when_they_have_no_pid() {
    let windows = parse_windows(&fixture("x11/windows.json"));
    assert!(windows.iter().all(|w| w.address != "0x800040"));
}

#[test]
fn should_focus_nothing_when_no_window_is_active() {
    let mut snapshot = fixture("x11/windows.json");
    snapshot["active"] = json!(0);
    assert!(parse_windows(&snapshot).iter().all(|w| !w.focused));
}

#[test]
fn should_return_no_windows_when_x11_output_is_malformed() {
    for bad in [
        json!(null),
        json!({}),
        json!("x"),
        json!({"windows": 3}),
        json!({"windows": [1, null, "x", {"id": 0, "pid": 1}, {"id": 1, "pid": "x"}]}),
    ] {
        assert!(parse_windows(&bad).is_empty());
    }
}

#[test]
fn should_route_by_title_marker_when_x11_windows_carry_it() {
    let windows = parse_windows(&fixture("x11/windows.json"));
    let list = json!([{"tty_name":"/dev/null", "pane_id":1, "window_id":0}]);
    let panes = parse_wezterm_panes(&list, Some(2448536), None, None);
    let routes = join(&panes, &windows);
    assert_eq!(routes.len(), 1);
    let route = routes.values().next().unwrap();
    assert_eq!(route.window.address, "0x800006");
    assert_eq!(route.window.workspace, 3);
}

#[test]
fn should_give_no_route_when_an_x11_marker_matches_no_window() {
    let windows = parse_windows(&fixture("x11/windows.json"));
    let list = json!([{"tty_name":"/dev/null", "pane_id":1, "window_id":0}]);
    let panes = parse_wezterm_panes(&list, Some(999), None, None);
    assert!(join(&panes, &windows).is_empty());
}

#[test]
fn should_accept_a_window_id_when_it_is_hex() {
    assert_eq!(parse_window_id("0x60001e"), Some(0x60001e));
    assert_eq!(parse_window_id("0xffffffff"), Some(u32::MAX));
}

#[test]
fn should_reject_a_window_id_when_it_is_not_a_32_bit_hex_number() {
    for bad in ["", "0x", "0x0", "1234", "0xzz", "0x1; rm", "0x100000000"] {
        assert_eq!(parse_window_id(bad), None, "{bad}");
    }
}

#[test]
fn should_build_an_active_window_request_when_focusing() {
    let event = active_window_message(0x60001e, 321);
    assert_eq!(event.format, 32);
    assert_eq!(event.window, 0x60001e);
    assert_eq!(event.type_, 321);
    assert_eq!(event.data.as_data32(), [2, 0, 0, 0, 0]);
}

#[test]
fn should_be_unavailable_when_display_is_unset() {
    let _display = Display::set(None);
    assert!(!Wm::X11.available());
    assert_ne!(Wm::detect(), Some(Wm::X11));
}

#[test]
fn should_be_unavailable_when_the_display_socket_is_missing() {
    let _display = Display::set(Some(":9999"));
    assert!(!Wm::X11.available());
}

#[test]
fn should_be_unavailable_when_display_is_not_a_local_number() {
    for bad in ["host:0", ":", ":x", ""] {
        let _display = Display::set(Some(bad));
        assert!(!Wm::X11.available(), "{bad}");
    }
}

#[test]
fn should_fail_without_hanging_when_the_x_server_is_unreachable() {
    let _display = Display::set(Some(":9999"));
    let rt = runtime();
    let start = std::time::Instant::now();
    assert!(rt.block_on(Wm::X11.windows()).is_err());
    assert!(rt.block_on(Wm::X11.active_address()).is_err());
    assert!(rt.block_on(Wm::X11.focus("0x60001e")).is_err());
    assert!(start.elapsed() < std::time::Duration::from_secs(3));
}

#[test]
fn should_reject_a_window_address_when_it_is_not_hex() {
    let _display = Display::set(Some(":9999"));
    let rt = runtime();
    for bad in ["", "0x", "1234", "0xzz", "0x1; rm"] {
        let err = rt.block_on(Wm::X11.focus(bad)).unwrap_err();
        assert_eq!(err.to_string(), "invalid window address", "{bad}");
    }
}
