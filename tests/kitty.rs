use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use switchboard::{
    route::WindowHint,
    route::join,
    sys::{ProcState, Stat},
    terminal::{PaneHandle, kitty_sockets, parse_kitty_panes},
    wm::Window,
};

fn stat(pid: i32, ppid: i32, comm: &str) -> Stat {
    Stat {
        pid,
        ppid,
        tty: 0,
        starttime: 1,
        state: ProcState::Sleeping,
        comm: comm.into(),
    }
}

#[test]
fn should_find_the_kitty_socket_when_a_window_process_carries_kitty_listen_on() {
    let stats = [
        stat(500, 1, "kitty"),
        stat(501, 500, "zsh"),
        stat(502, 500, "zsh"),
        stat(600, 1, "zsh"),
    ];
    let environ = |pid| match pid {
        501 => Some(b"TERM=xterm-kitty\0".to_vec()),
        502 => Some(b"KITTY_WINDOW_ID=2\0KITTY_LISTEN_ON=unix:/tmp/kitty-500\0".to_vec()),
        600 => Some(b"KITTY_LISTEN_ON=unix:/tmp/kitty-600\0".to_vec()),
        _ => None,
    };
    assert_eq!(
        kitty_sockets(&stats, 500, environ, None),
        [PathBuf::from("/tmp/kitty-500")]
    );
    assert!(kitty_sockets(&stats, 700, environ, None).is_empty());
}

#[test]
fn should_keep_the_at_sign_when_kitty_listens_on_an_abstract_socket() {
    let stats = [stat(500, 1, "kitty"), stat(501, 500, "zsh")];
    let environ = |_| Some(b"KITTY_LISTEN_ON=unix:@kitty-500\0".to_vec());
    assert_eq!(
        kitty_sockets(&stats, 500, environ, None),
        [PathBuf::from("@kitty-500")]
    );
}

#[test]
fn should_find_no_kitty_socket_when_kitty_listens_on_tcp_or_not_at_all() {
    let stats = [stat(500, 1, "kitty"), stat(501, 500, "zsh")];
    let tcp = |_| Some(b"KITTY_LISTEN_ON=tcp:localhost:5000\0".to_vec());
    assert!(kitty_sockets(&stats, 500, tcp, None).is_empty());
    assert!(kitty_sockets(&stats, 500, |_| Some(b"TERM=xterm-kitty\0".to_vec()), None).is_empty());
    assert!(kitty_sockets(&stats, 500, |_| None, Some("/nonexistent/kitty-{pid}")).is_empty());
}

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
    assert_eq!(
        routes[&switchboard::model::location::Location::Tty(103)]
            .window
            .address,
        "0x1"
    );
    assert!(routes[&switchboard::model::location::Location::Tty(103)].focused());
    assert!(!routes[&switchboard::model::location::Location::Tty(101)].focused());
}

#[test]
fn should_give_no_route_when_one_kitty_process_owns_several_windows() {
    let panes = parse_kitty_panes(&fixture(), 500, Path::new("/s"), &tty_of);
    let routes = join(&panes, &[window("0x1", 500), window("0x2", 500)]);
    assert!(routes.is_empty());
}
