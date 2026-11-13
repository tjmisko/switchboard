#![cfg(target_os = "linux")]
use switchboard::{
    route::WindowHint,
    route::join,
    terminal::{PaneHandle, parse_kitty_panes},
    wm::Window,
};
use serde_json::{Value, json};
use std::path::Path;

fn fixture() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kitty/ls.json");
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn tty_of(pid: i32) -> Option<i32> {
    match pid {
        1001 => Some(101),
        2001 => Some(102),
        3001 => Some(103),
        3002 => Some(103),
        _ => None,
    }
}

fn window(address: &str, pid: i32) -> Window {
    Window {
        address: address.into(),
        pid,
        class: "kitty".into(),
        title: "t".into(),
        tag: None,
        workspace: 2,
        at: (10, 20),
        focused: true,
    }
}

#[test]
fn should_parse_panes_when_given_a_captured_kitty_ls() {
    let panes = parse_kitty_panes(&fixture(), 500, Path::new("/run/k-500"), &tty_of);
    assert_eq!(panes.len(), 3);
    assert_eq!(panes[0].tab, 1);
    assert_eq!(panes[2].tab, 2);
    assert_eq!(panes[2].col, 1);
    assert_eq!(panes[2].tty, 103);
    assert_eq!(panes[2].window, WindowHint::Pid(500));
    assert_eq!(
        panes[2].handle,
        PaneHandle::Kitty {
            socket: "/run/k-500".into(),
            window: 3
        }
    );
}

#[test]
fn should_mark_only_the_focused_window_when_a_tab_has_several_splits() {
    let panes = parse_kitty_panes(&fixture(), 500, Path::new("/s"), &tty_of);
    let focused: Vec<_> = panes.iter().map(|p| p.focused).collect();
    assert_eq!(focused, [false, false, true]);
}

#[test]
fn should_resolve_the_tty_through_foreground_processes_when_the_shell_pid_is_unknown() {
    let only_agent = |pid: i32| (pid == 3002).then_some(103);
    let panes = parse_kitty_panes(&fixture(), 500, Path::new("/s"), &only_agent);
    assert_eq!(panes.len(), 1);
    assert_eq!(panes[0].tty, 103);
}

#[test]
fn should_return_no_panes_when_no_tty_resolves() {
    let panes = parse_kitty_panes(&fixture(), 500, Path::new("/s"), &|_| None);
    assert!(panes.is_empty());
}

#[test]
fn should_return_no_panes_when_kitty_output_is_malformed() {
    for bad in [
        json!(null),
        json!({}),
        json!("x"),
        json!([1, null]),
        json!([{"tabs": 3}]),
        json!([{"tabs": [{"windows": [{"pid": 1001}]}]}]),
        json!([{"tabs": [{"windows": "x"}]}]),
    ] {
        assert!(parse_kitty_panes(&bad, 1, Path::new("/s"), &tty_of).is_empty());
    }
}

#[test]
fn should_route_by_pid_when_one_window_manager_window_belongs_to_the_kitty_process() {
    let panes = parse_kitty_panes(&fixture(), 500, Path::new("/s"), &tty_of);
    let routes = join(&panes, &[window("0x1", 500), window("0x2", 600)]);
    assert_eq!(routes.len(), 3);
    assert_eq!(routes[&switchboard::model::location::Location::Tty(103)].window.address, "0x1");
    assert!(routes[&switchboard::model::location::Location::Tty(103)].focused());
    assert!(!routes[&switchboard::model::location::Location::Tty(101)].focused());
}

#[test]
fn should_give_no_route_when_one_kitty_process_owns_several_windows() {
    let panes = parse_kitty_panes(&fixture(), 500, Path::new("/s"), &tty_of);
    let routes = join(&panes, &[window("0x1", 500), window("0x2", 500)]);
    assert!(routes.is_empty());
}
