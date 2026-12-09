#![cfg(target_os = "linux")]

use serde_json::Value;
use std::path::{Path, PathBuf};
use switchboard::{
    model::location::Location,
    mux::ss::parse_ss,
    mux::zellij::{Session, ZellijProc, build_panes, parse_clients, server_socket, sessions},
    route::{WindowHint, join},
    sys::{ProcState, Stat},
    terminal::{PaneHandle, Terminal, parse_kitty_panes},
    wm::Window,
};

const KITTY_TTY: i32 = 103;
const WORK: &str = "/run/user/1000/zellij/0.46.1/work";
const IDLE: &str = "/run/user/1000/zellij/0.46.1/idle";

fn fixture(name: &str) -> String {
    std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures")
            .join(name),
    )
    .unwrap()
}

fn stat(pid: i32, ppid: i32, tty: i32, comm: &str) -> Stat {
    Stat {
        pid,
        ppid,
        tty,
        starttime: 1,
        state: ProcState::Sleeping,
        comm: comm.into(),
    }
}

fn proc(pid: i32, tty: i32, server: Option<&str>, sockets: &[u64]) -> ZellijProc {
    ZellijProc {
        pid,
        tty,
        server: server.map(PathBuf::from),
        sockets: sockets.to_vec(),
    }
}

// A client in the kitty pane on tty 103 attached to `work`; a `zellij action` run from
// one of its panes; and a second session, `idle`, with no client.
fn procs() -> Vec<ZellijProc> {
    vec![
        proc(600, KITTY_TTY, None, &[9003]),
        proc(610, 202, None, &[9005]),
        proc(700, 0, Some(WORK), &[9001, 9002, 9004]),
        proc(800, 0, Some(IDLE), &[9101]),
    ]
}

fn stats() -> Vec<Stat> {
    vec![
        stat(600, 50, KITTY_TTY, "zellij"),
        stat(610, 702, 202, "zellij"),
        stat(700, 1, 0, "zellij"),
        stat(701, 700, 201, "zsh"),
        stat(702, 700, 202, "zsh"),
        stat(703, 702, 202, "claude"),
        stat(800, 1, 0, "zellij"),
        stat(801, 800, 301, "zsh"),
    ]
}

fn environ(pid: i32) -> Option<Vec<u8>> {
    match pid {
        701 => Some(b"ZELLIJ=0\0ZELLIJ_SESSION_NAME=work\0ZELLIJ_PANE_ID=0\0".to_vec()),
        702 => Some(b"ZELLIJ_SESSION_NAME=work\0ZELLIJ_PANE_ID=1\0".to_vec()),
        703 => Some(b"ZELLIJ_SESSION_NAME=work\0ZELLIJ_PANE_ID=1\0".to_vec()),
        801 => Some(b"ZELLIJ_SESSION_NAME=idle\0ZELLIJ_PANE_ID=0\0".to_vec()),
        _ => None,
    }
}

fn found() -> Vec<Session> {
    sessions(
        &procs(),
        &stats(),
        environ,
        &parse_ss(&fixture("zellij/ss.txt")),
    )
}

fn kitty_ls() -> Value {
    serde_json::from_str(&fixture("kitty/ls.json")).unwrap()
}

fn kitty_tty(pid: i32) -> Option<i32> {
    match pid {
        1001 => Some(101),
        2001 => Some(102),
        3001 | 3002 => Some(KITTY_TTY),
        _ => None,
    }
}

fn kitty_window() -> Window {
    Window {
        address: "0x1".into(),
        pid: 500,
        class: "kitty".into(),
        title: "t".into(),
        tag: None,
        workspace: 2,
        at: (10, 20),
        focused: true,
    }
}

fn zellij_in_kitty() -> Vec<switchboard::terminal::Pane> {
    let mut panes = parse_kitty_panes(&kitty_ls(), 500, Path::new("/run/k-500"), &kitty_tty);
    let work = found().into_iter().find(|s| s.name == "work").unwrap();
    panes.extend(build_panes(
        &work,
        &parse_clients(&fixture("zellij/list-clients.txt")),
    ));
    panes
}

#[test]
fn should_read_the_socket_path_when_a_process_is_a_zellij_server() {
    let argv = |args: &[&str]| args.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    assert_eq!(
        server_socket(&argv(&["zellij", "--server", WORK])),
        Some(PathBuf::from(WORK))
    );
    assert_eq!(server_socket(&argv(&["zellij"])), None);
    assert_eq!(server_socket(&argv(&["zellij", "attach", "work"])), None);
    assert_eq!(server_socket(&argv(&["zellij", "--server"])), None);
}

#[test]
fn should_map_the_client_tty_to_its_session_when_the_client_socket_peers_with_the_server() {
    let work = found().into_iter().find(|s| s.name == "work").unwrap();
    assert_eq!(work.socket, PathBuf::from(WORK));
    assert_eq!(work.panes, [(0, 201), (1, 202)]);
    assert_eq!(work.host_tty, Some(KITTY_TTY));
}

#[test]
fn should_give_no_host_when_the_session_has_no_client() {
    let idle = found().into_iter().find(|s| s.name == "idle").unwrap();
    assert_eq!(idle.panes, [(0, 301)]);
    assert_eq!(idle.host_tty, None);
    assert!(build_panes(&idle, &[0]).is_empty());
}

#[test]
fn should_give_no_host_when_two_terminals_attach_to_one_session() {
    let mut procs = procs();
    procs.push(proc(620, 104, None, &[9005]));
    procs.retain(|p| p.pid != 610);
    let work = sessions(
        &procs,
        &stats(),
        environ,
        &parse_ss(&fixture("zellij/ss.txt")),
    )
    .into_iter()
    .find(|s| s.name == "work")
    .unwrap();
    assert_eq!(work.host_tty, None);
}

#[test]
fn should_keep_one_host_when_two_clients_share_the_same_tty() {
    let mut procs = procs();
    procs.push(proc(620, KITTY_TTY, None, &[9005]));
    let work = sessions(
        &procs,
        &stats(),
        environ,
        &parse_ss(&fixture("zellij/ss.txt")),
    )
    .into_iter()
    .find(|s| s.name == "work")
    .unwrap();
    assert_eq!(work.host_tty, Some(KITTY_TTY));
}

#[test]
fn should_skip_a_server_when_no_child_names_its_session() {
    let none = |_| None;
    let table = parse_ss(&fixture("zellij/ss.txt"));
    assert!(sessions(&procs(), &stats(), none, &table).is_empty());
    let blank = |_| Some(b"ZELLIJ_SESSION_NAME=\0ZELLIJ_PANE_ID=0\0".to_vec());
    assert!(sessions(&procs(), &stats(), blank, &table).is_empty());
    let bad_id = |_| Some(b"ZELLIJ_SESSION_NAME=work\0ZELLIJ_PANE_ID=x\0".to_vec());
    assert!(sessions(&procs(), &stats(), bad_id, &table).is_empty());
}

#[test]
fn should_give_no_host_when_the_socket_table_is_empty() {
    assert!(
        sessions(&procs(), &stats(), environ, &[])
            .iter()
            .all(|s| s.host_tty.is_none())
    );
}

#[test]
fn should_parse_focused_terminal_panes_when_given_list_clients_output() {
    assert_eq!(parse_clients(&fixture("zellij/list-clients.txt")), [1]);
    let two = "CLIENT_ID ZELLIJ_PANE_ID RUNNING_COMMAND\n1 terminal_4 vim x\n2 plugin_1 N/A\n3 terminal_7\n";
    assert_eq!(parse_clients(two), [4, 7]);
    assert!(parse_clients("").is_empty());
    assert!(parse_clients("garbage\nterminal_1\n1 terminal_x\n").is_empty());
}

#[test]
fn should_build_panes_on_the_host_tty_when_the_session_has_one_client() {
    let work = found().into_iter().find(|s| s.name == "work").unwrap();
    let panes = build_panes(&work, &[1]);
    assert_eq!(panes.len(), 2);
    assert!(panes.iter().all(|p| p.terminal == Terminal::Zellij));
    assert!(
        panes
            .iter()
            .all(|p| p.window == WindowHint::HostTty(KITTY_TTY))
    );
    assert_eq!(
        panes[1].handle,
        PaneHandle::Zellij {
            session: "work".into(),
            pane: 1
        }
    );
    assert_eq!(
        panes.iter().map(|p| p.focused).collect::<Vec<_>>(),
        [false, true]
    );
}

#[test]
fn should_chain_the_kitty_window_then_the_zellij_pane_when_zellij_runs_in_kitty() {
    let routes = join(&zellij_in_kitty(), &[kitty_window()]);
    let route = &routes[&Location::Tty(202)];
    assert_eq!(route.chain.len(), 2);
    assert_eq!(
        route.chain[0].handle,
        PaneHandle::Kitty {
            socket: "/run/k-500".into(),
            window: 3
        }
    );
    assert_eq!(
        route.pane().handle,
        PaneHandle::Zellij {
            session: "work".into(),
            pane: 1
        }
    );
    assert_eq!(route.window.address, "0x1");
    assert!(route.focused());
    assert!(!routes[&Location::Tty(201)].focused());
    assert_eq!(routes[&Location::Tty(201)].chain.len(), 2);
}

#[test]
fn should_give_no_zellij_route_when_no_kitty_pane_owns_the_client_tty() {
    let panes: Vec<_> = zellij_in_kitty()
        .into_iter()
        .filter(|p| p.tty != KITTY_TTY)
        .collect();
    let routes = join(&panes, &[kitty_window()]);
    assert!(!routes.contains_key(&Location::Tty(201)));
    assert!(!routes.contains_key(&Location::Tty(202)));
}
