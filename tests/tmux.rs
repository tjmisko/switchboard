mod common;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use switchboard::{
    model::location::Location,
    route::WindowHint,
    route::join,
    sys::{ProcState, Stat},
    terminal::{PaneHandle, parse_tmux_panes, parse_wezterm_panes, tmux_sockets},
    wm::parse_hyprland_windows,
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
fn should_find_each_tmux_socket_when_a_pane_process_carries_tmux() {
    let stats = [
        stat(10, 1, "tmux: server"),
        stat(11, 10, "zsh"),
        stat(20, 1, "tmux"),
        stat(21, 20, "bash"),
        stat(22, 20, "bash"),
        stat(30, 1, "zsh"),
    ];
    let environ = |pid| match pid {
        11 => Some(b"TERM=tmux\0TMUX=/tmp/tmux-1000/default,10,0\0TMUX_PANE=%0\0".to_vec()),
        21 => Some(b"NOT_TMUX=/tmp/wrong,1,0\0".to_vec()),
        22 => Some(b"TMUX=/private/tmp/a,b/work,20,3\0".to_vec()),
        30 => Some(b"TMUX=/tmp/not-a-pane,1,0\0".to_vec()),
        _ => None,
    };
    assert_eq!(
        tmux_sockets(&stats, environ, None),
        [
            PathBuf::from("/tmp/tmux-1000/default"),
            PathBuf::from("/private/tmp/a,b/work")
        ]
    );
}

#[cfg(unix)]
#[test]
fn should_find_a_tmux_socket_in_the_default_socket_directory_when_the_process_table_gives_none() {
    let dir = common::scratch_dir(format!("sb-tmux-{}", std::process::id()));
    let _listener = std::os::unix::net::UnixListener::bind(dir.join("default")).unwrap();
    std::fs::write(dir.join("notes"), b"").unwrap();
    let stats = [stat(10, 1, "tmux"), stat(11, 10, "zsh")];
    assert_eq!(
        tmux_sockets(&stats, |_| None, Some(&dir)),
        [dir.join("default")]
    );
    assert!(tmux_sockets(&stats, |_| None, None).is_empty());
}

#[cfg(unix)]
#[test]
fn should_leave_the_default_socket_directory_alone_when_no_tmux_runs_or_a_pane_names_the_socket() {
    let dir = common::scratch_dir(format!("sb-tmux-idle-{}", std::process::id()));
    let _listener = std::os::unix::net::UnixListener::bind(dir.join("default")).unwrap();
    assert!(tmux_sockets(&[stat(11, 1, "zsh")], |_| None, Some(&dir)).is_empty());
    let stats = [stat(10, 1, "tmux"), stat(11, 10, "zsh")];
    let environ = |_| Some(b"TMUX=/tmp/other,10,0\0".to_vec());
    assert_eq!(
        tmux_sockets(&stats, environ, Some(&dir)),
        [PathBuf::from("/tmp/other")]
    );
}

fn fixture_text(path: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(path);
    std::fs::read_to_string(path).unwrap()
}

fn fixture(path: &str) -> Value {
    serde_json::from_str(&fixture_text(path)).unwrap()
}

fn captured() -> Vec<switchboard::terminal::Pane> {
    parse_tmux_panes(
        &fixture_text("tmux/list-panes.tsv"),
        &fixture_text("tmux/list-clients.tsv"),
        Path::new("/tmp/scrubbed/t.sock"),
    )
    .unwrap()
}

#[test]
fn should_parse_panes_when_given_captured_tmux_output() {
    let panes = captured();
    assert_eq!(panes.len(), 3);
    assert_eq!((panes[1].tab, panes[1].col, panes[1].row), (0, 101, 0));
    assert_eq!(panes[2].tab, 1);
    assert!(matches!(
        &panes[0].handle,
        PaneHandle::Tmux { pane, client, .. } if pane == "%0" && client == "/dev/null"
    ));
    assert!(matches!(panes[0].window, WindowHint::HostTty(_)));
}

#[test]
fn should_mark_only_the_active_pane_of_the_active_window_when_parsing_focus() {
    let focused: Vec<_> = captured().iter().map(|p| p.focused).collect();
    assert_eq!(focused, [false, false, true]);
}

#[test]
fn should_skip_panes_when_their_session_has_no_client() {
    let panes = parse_tmux_panes(
        &fixture_text("tmux/list-panes.tsv"),
        "",
        Path::new("/tmp/s"),
    )
    .unwrap();
    assert!(panes.is_empty());
}

#[test]
fn should_skip_panes_when_two_clients_are_attached_and_none_is_uniquely_focused() {
    let panes = fixture_text("tmux/list-panes.tsv");
    for clients in [
        "/dev/null\t$0\tattached\n/dev/zero\t$0\tattached\n",
        "/dev/null\t$0\tattached,focused\n/dev/zero\t$0\tattached,focused\n",
    ] {
        assert!(
            parse_tmux_panes(&panes, clients, Path::new("/tmp/s"))
                .unwrap()
                .is_empty()
        );
    }
}

#[test]
fn should_pick_the_focused_client_when_two_are_attached() {
    let clients = "/dev/null\t$0\tattached\n/dev/zero\t$0\tattached,focused\n";
    let panes = parse_tmux_panes(
        &fixture_text("tmux/list-panes.tsv"),
        clients,
        Path::new("/tmp/s"),
    )
    .unwrap();
    assert_eq!(panes.len(), 3);
    assert!(matches!(
        &panes[0].handle,
        PaneHandle::Tmux { client, .. } if client == "/dev/zero"
    ));
}

#[test]
fn should_keep_tabs_in_the_title_when_parsing_a_pane() {
    let line = "%0\t/dev/random\t$0\t0\t1\t1\t0\t0\ta\tb\tc\n";
    let clients = "/dev/null\t$0\tattached\n";
    let panes = parse_tmux_panes(line, clients, Path::new("/tmp/s")).unwrap();
    assert_eq!(panes[0].title, "a\tb\tc");
}

#[test]
fn should_return_an_error_when_tmux_output_is_malformed() {
    let clients = "/dev/null\t$0\tattached\n";
    for bad in [
        "garbage\n",
        "%0\t/dev/random\n",
        "x0\t/dev/random\t$0\t0\t1\t1\t0\t0\tt\n",
        "%0\t/dev/random\t$0\tzero\t1\t1\t0\t0\tt\n",
    ] {
        assert!(
            parse_tmux_panes(bad, clients, Path::new("/tmp/s")).is_err(),
            "{bad}"
        );
    }
    assert!(parse_tmux_panes("", "bad client line\n", Path::new("/tmp/s")).is_err());
}

#[test]
fn should_return_no_pane_when_the_tmux_tty_does_not_resolve() {
    let line = "%0\t/nonexistent/pts\t$0\t0\t1\t1\t0\t0\tt\n";
    let clients = "/dev/null\t$0\tattached\n";
    assert!(
        parse_tmux_panes(line, clients, Path::new("/tmp/s"))
            .unwrap()
            .is_empty()
    );
    let line = "%0\t/dev/random\t$0\t0\t1\t1\t0\t0\tt\n";
    let clients = "/nonexistent/pts\t$0\tattached\n";
    assert!(
        parse_tmux_panes(line, clients, Path::new("/tmp/s"))
            .unwrap()
            .is_empty()
    );
}

fn wezterm_outer(window_id: u64, gui: i64) -> Vec<switchboard::terminal::Pane> {
    let list =
        json!([{"tty_name":"/dev/null", "pane_id":9, "window_id":window_id, "is_active":true}]);
    parse_wezterm_panes(&list, Some(gui), None, None)
}

#[test]
fn should_chain_the_wezterm_pane_then_the_tmux_pane_when_tmux_runs_in_wezterm() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let mut panes = wezterm_outer(0, 2448536);
    panes.extend(captured());
    let routes = join(&panes, &windows);
    let inner = routes.values().find(|r| r.chain.len() == 2).unwrap();
    assert!(matches!(inner.chain[0].handle, PaneHandle::WezTerm { .. }));
    assert!(matches!(inner.pane().handle, PaneHandle::Tmux { .. }));
    assert_eq!(routes.len(), 4);
    let outer = routes.values().filter(|r| r.chain.len() == 1).count();
    assert_eq!(outer, 1);
}

#[test]
fn should_give_no_tmux_route_when_the_outer_window_is_ambiguous() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let mut panes = wezterm_outer(0, 2450648);
    panes.extend(captured());
    assert!(join(&panes, &windows).is_empty());
}

#[test]
fn should_give_no_tmux_route_when_no_pane_owns_the_client_tty() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    assert!(join(&captured(), &windows).is_empty());
}

#[test]
fn should_give_no_tmux_route_when_two_panes_share_the_client_tty() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let mut panes = wezterm_outer(0, 2448536);
    let mut twin = panes[0].clone();
    twin.handle = PaneHandle::WezTerm {
        socket: None,
        gui: Some(2448536),
        window: 0,
        pane: 10,
    };
    panes.push(twin);
    panes.extend(captured());
    assert!(join(&panes, &windows).values().all(|r| r.chain.len() == 1));
}

#[test]
fn should_stop_resolving_when_host_ttys_form_a_cycle() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let mut panes = captured();
    let a = panes[0].tty;
    let b = panes[1].tty;
    panes[0].window = WindowHint::HostTty(b);
    panes[1].window = WindowHint::HostTty(a);
    assert!(join(&panes[..2], &windows).is_empty());
    panes[0].window = WindowHint::HostTty(a);
    assert!(join(&panes[..1], &windows).is_empty());
}

#[test]
fn should_resolve_two_host_hops_when_tmux_nests_inside_tmux_inside_wezterm() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let mut panes = wezterm_outer(0, 2448536);
    let mut mid = captured();
    mid.truncate(1);
    let mut inner = captured();
    inner.truncate(1);
    inner[0].tty = 1234;
    inner[0].window = WindowHint::HostTty(mid[0].tty);
    panes.extend(mid);
    panes.extend(inner);
    let routes = join(&panes, &windows);
    assert_eq!(routes[&Location::Tty(1234)].chain.len(), 3);
}

#[test]
fn should_give_no_route_when_nesting_exceeds_two_host_hops() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let mut panes = wezterm_outer(0, 2448536);
    let base = captured()[0].clone();
    let mut previous = panes[0].tty;
    for tty in [1001, 1002, 1003] {
        let mut pane = base.clone();
        pane.tty = tty;
        pane.window = WindowHint::HostTty(previous);
        previous = tty;
        panes.push(pane);
    }
    let routes = join(&panes, &windows);
    assert_eq!(routes[&Location::Tty(1002)].chain.len(), 3);
    assert!(!routes.contains_key(&Location::Tty(1003)));
}

#[test]
fn should_report_focus_only_when_every_pane_in_the_chain_is_focused() {
    let windows = parse_hyprland_windows(&fixture("hyprland/clients.json"));
    let mut panes = wezterm_outer(0, 2448536);
    panes.extend(captured());
    let focused: Vec<_> = join(&panes, &windows)
        .into_values()
        .filter(|r| r.chain.len() == 2)
        .map(|r| (r.pane().tab, r.focused()))
        .collect();
    assert!(
        focused
            .iter()
            .all(|(tab, f)| *f == (*tab == 1 && windows[0].focused))
    );
}
