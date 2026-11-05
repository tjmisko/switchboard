use switchboard::{
    nav::join,
    terminal::{PaneHandle, Terminal, parse_wezterm_panes},
    wm::{Wm, parse_hyprland_windows},
};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, path::Path};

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

#[test]
fn should_parse_windows_when_given_captured_hyprland_clients() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    assert_eq!(windows.len(), 3);
    assert_eq!(windows[0].workspace, 4);
    assert_eq!(windows[0].at, (8, 38));
    assert!(windows[0].focused);
    assert!(!windows[1].focused);
}

#[test]
fn should_skip_unmapped_windows_when_parsing_hyprland_clients() {
    let clients = json!([
        {"address":"0x1", "pid":1, "mapped":false},
        {"address":"0x2", "pid":2, "mapped":true},
    ]);
    let windows = parse_hyprland_windows(&clients);
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].workspace, 0);
}

#[test]
fn should_return_nothing_when_hyprland_output_is_malformed() {
    for bad in [json!(null), json!({}), json!("x"), json!([1, null, "x"])] {
        assert!(parse_hyprland_windows(&bad).is_empty());
    }
}

#[test]
fn should_parse_panes_when_given_captured_wezterm_list() {
    let panes = parse_wezterm_panes(&fixture("wezterm/list.json"), Some(2450648), None, None);
    assert_eq!(panes.len(), 3);
    assert_eq!(panes[1].tab, 10);
    assert!(matches!(
        panes[0].handle,
        PaneHandle::WezTerm {
            gui: Some(2450648),
            window: 7,
            pane: 9,
            ..
        }
    ));
}

#[test]
fn should_return_no_panes_when_wezterm_output_is_malformed() {
    for bad in [
        json!(null),
        json!({}),
        json!([{"pane_id":1}]),
        json!([{"tty_name":"/dev/null"}]),
    ] {
        assert!(parse_wezterm_panes(&bad, None, None, None).is_empty());
    }
}

#[test]
fn should_give_no_route_when_two_windows_carry_the_same_tag() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let list = json!([{"tty_name":"/dev/null", "pane_id":1, "window_id":0}]);
    let panes = parse_wezterm_panes(&list, Some(2450648), None, None);
    assert!(join(&panes, &windows).is_empty());
    let panes = parse_wezterm_panes(&list, Some(2448536), None, None);
    assert_eq!(join(&panes, &windows).len(), 1);
}

#[test]
fn should_route_by_pid_when_the_hint_is_a_pid_and_unique() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let mut panes = parse_wezterm_panes(
        &json!([{"tty_name":"/dev/null", "pane_id":1, "window_id":0}]),
        None,
        None,
        None,
    );
    panes[0].window = switchboard::terminal::WindowHint::Pid(2448536);
    assert_eq!(join(&panes, &windows).len(), 1);
    panes[0].window = switchboard::terminal::WindowHint::Pid(2450648);
    assert!(join(&panes, &windows).is_empty());
}

#[test]
fn should_report_unsupported_when_there_is_no_window_manager() {
    let rt = runtime();
    assert!(rt.block_on(Wm::None.windows()).unwrap().is_empty());
    assert_eq!(rt.block_on(Wm::None.active_address()).unwrap(), None);
    let err = rt.block_on(Wm::None.focus("0x1")).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::Unsupported);
    assert_eq!(err.to_string(), "unsupported");
}

#[test]
fn should_reject_a_window_address_when_it_is_not_hex() {
    let rt = runtime();
    for bad in ["", "0x", "1234", "0xzz", "0x1; rm"] {
        assert!(rt.block_on(Wm::Hyprland.focus(bad)).is_err(), "{bad}");
    }
}

fn fake(dir: &Path, name: &str, log: &Path, stdout: &str) {
    let path = dir.join(name);
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\necho \"{name} $*\" >> {}\ncat <<'EOF'\n{stdout}\nEOF\n",
            log.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn should_build_the_expected_commands_when_activating_and_focusing_with_fakes() {
    let dir = std::env::temp_dir().join(format!("switchboard-seams-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("argv.log");
    fake(&dir, "wezterm", &log, "[]");
    fake(&dir, "hyprctl", &log, "{}");
    let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
    unsafe { std::env::set_var("PATH", path) };
    let rt = runtime();
    let handle = PaneHandle::WezTerm {
        socket: None,
        gui: Some(1),
        window: 2,
        pane: 3,
    };
    rt.block_on(Terminal::WezTerm.activate(&handle)).unwrap();
    rt.block_on(Wm::Hyprland.focus("0xabc")).unwrap();
    assert!(!rt.block_on(Terminal::WezTerm.is_active(&handle)).unwrap());
    let lines: Vec<_> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    assert_eq!(
        lines[0],
        "wezterm cli --no-auto-start activate-pane --pane-id 3"
    );
    assert!(lines[1].starts_with("hyprctl eval "));
    assert!(lines[1].contains("address:0xabc"));
    assert!(Terminal::WezTerm.available());
    std::fs::remove_dir_all(&dir).unwrap();
}
