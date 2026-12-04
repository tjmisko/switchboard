#![cfg(target_os = "linux")]
mod common;

use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use switchboard::model::location::Location;
use switchboard::model::status::Status;
use switchboard::{
    Harness, Switchboard,
    model::events::{Action, Event, EventKind, Hook},
    mux::herdr::{
        self, HerdrPane, HerdrProc, Scan, Server, authority, build_scan, parse_panes, parse_ss,
        topology, tty_from_info,
    },
    process::Process,
    route::WindowHint,
    route::{Route, join},
    terminal::{Pane, PaneHandle, Terminal, parse_wezterm_panes},
    wire,
    wm::parse_hyprland_windows,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixListener,
};

fn fixture(path: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(path);
    std::fs::read_to_string(path).unwrap()
}

fn json_fixture(path: &str) -> Value {
    serde_json::from_str(&fixture(path)).unwrap()
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

static NEXT: AtomicU32 = AtomicU32::new(0);

fn socket_path() -> PathBuf {
    common::scratch(format!(
        "sbh-{}-{}.sock",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ))
}

struct Fake {
    path: PathBuf,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

fn serve(reply: Option<String>) -> Fake {
    let path = socket_path();
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let seen = requests.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (reader, mut writer) = stream.into_split();
            let mut line = String::new();
            let _ = BufReader::new(reader).read_line(&mut line).await;
            seen.lock().unwrap().push(line);
            match &reply {
                Some(reply) => {
                    let _ = writer.write_all(format!("{reply}\n").as_bytes()).await;
                }
                None => tokio::time::sleep(Duration::from_secs(10)).await,
            }
        }
    });
    Fake { path, requests }
}

fn ok(result: Value) -> Option<String> {
    Some(json!({"id": "switchboard", "result": result}).to_string())
}

fn pane(tty: i32, window: WindowHint) -> Pane {
    Pane {
        tty,
        terminal: Terminal::Herdr,
        handle: PaneHandle::Herdr {
            socket: PathBuf::from("/x/herdr.sock"),
            pane: format!("p_{tty}"),
        },
        window,
        focused: true,
        tab: 0,
        col: 0,
        row: 0,
        title: String::new(),
    }
}

fn wezterm_host(gui: i64) -> (Pane, i32) {
    let list = json!([{"tty_name":"/dev/null", "pane_id":1, "window_id":0}]);
    let pane = parse_wezterm_panes(&list, Some(gui), None, None).remove(0);
    let tty = pane.tty;
    (pane, tty)
}

fn windows() -> Vec<switchboard::wm::Window> {
    parse_hyprland_windows(&json_fixture("hyprland/clients.json"))
}

fn herdr_pane(id: &str, agent: Option<&str>, status: &str) -> HerdrPane {
    HerdrPane {
        pane_id: id.into(),
        terminal_id: format!("t{id}"),
        tab: 1,
        focused: false,
        agent: agent.map(String::from),
        status: status.into(),
        title: String::new(),
    }
}

#[test]
fn should_parse_panes_when_given_captured_pane_list() {
    let panes = parse_panes(&json_fixture("herdr/pane_list.json"));
    assert_eq!(panes.len(), 5);
    assert_eq!(panes[0].pane_id, "p_1");
    assert_eq!(panes[0].terminal_id, "t_1");
    assert_eq!(panes[0].tab, 2);
    assert_eq!(panes[2].tab, 3);
    assert!(panes[0].focused);
    assert!(!panes[1].focused);
    assert_eq!(panes[0].title, "claude");
    assert_eq!(panes[3].agent, None);
}

#[test]
fn should_return_no_panes_when_herdr_output_is_malformed() {
    for bad in [
        json!(null),
        json!({}),
        json!("x"),
        json!({"panes": "x"}),
        json!({"panes": [1, null, {"pane_id": "p"}, {"terminal_id": "t"}]}),
    ] {
        assert!(parse_panes(&bad).is_empty());
    }
}

#[test]
fn should_cap_the_pane_count_when_a_server_lists_too_many() {
    let many: Vec<Value> = (0..500)
        .map(|i| json!({"pane_id": format!("p{i}"), "terminal_id": format!("t{i}")}))
        .collect();
    assert_eq!(parse_panes(&json!({"panes": many})).len(), 64);
}

#[test]
fn should_grant_authority_only_when_an_agent_is_present_and_status_is_known() {
    let panes = parse_panes(&json_fixture("herdr/pane_list.json"));
    let got: Vec<_> = panes.iter().map(authority).collect();
    assert_eq!(got, [Some(1), Some(3), Some(2), None, None]);
}

#[test]
fn should_read_the_tty_when_process_info_names_a_pts() {
    let info = json_fixture("herdr/process_info.json");
    assert_eq!(
        tty_from_info(&info, |p| (p == "/dev/pts/7").then_some(77)),
        Some(77)
    );
}

#[test]
fn should_reject_the_tty_when_it_is_not_a_pts_or_is_missing() {
    let info = json!({"process_info": {"tty": "/dev/null"}});
    assert_eq!(tty_from_info(&info, |_| Some(1)), None);
    for bad in [
        json!(null),
        json!({}),
        json!({"process_info": {}}),
        json!({"process_info": {"shell_pid": -1}}),
    ] {
        assert_eq!(tty_from_info(&bad, |_| Some(1)), None);
    }
}

#[test]
fn should_parse_only_stream_rows_when_given_ss_output() {
    let socks = parse_ss(&fixture("herdr/ss.txt"));
    assert_eq!(socks.len(), 7);
    assert_eq!(socks[0].name, "/run/user/1000/herdr/herdr.sock");
    assert_eq!(socks[2].peer, 1004);
    assert_eq!(socks[4].name, "");
}

fn procs() -> Vec<HerdrProc> {
    vec![
        HerdrProc {
            pid: 100,
            tty: 0,
            starttime: 10,
            sockets: vec![1001, 1002, 1003, 1005],
        },
        HerdrProc {
            pid: 200,
            tty: 34816,
            starttime: 50,
            sockets: vec![1004],
        },
        HerdrProc {
            pid: 201,
            tty: 34817,
            starttime: 90,
            sockets: vec![1006],
        },
    ]
}

#[test]
fn should_find_the_server_and_newest_client_when_given_the_socket_table() {
    let servers = topology(&procs(), &parse_ss(&fixture("herdr/ss.txt")));
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].pid, 100);
    assert_eq!(servers[0].api, Path::new("/run/user/1000/herdr/herdr.sock"));
    assert_eq!(servers[0].host_tty, Some(34817));
}

#[test]
fn should_choose_the_higher_pid_when_clients_started_together() {
    let mut procs = procs();
    procs[1].starttime = 90;
    let servers = topology(&procs, &parse_ss(&fixture("herdr/ss.txt")));
    assert_eq!(servers[0].host_tty, Some(34817));
    procs[1].pid = 300;
    let servers = topology(&procs, &parse_ss(&fixture("herdr/ss.txt")));
    assert_eq!(servers[0].host_tty, Some(34816));
}

#[test]
fn should_find_no_host_when_clients_have_no_controlling_tty() {
    let mut procs = procs();
    procs[1].tty = 0;
    procs[2].tty = 0;
    let servers = topology(&procs, &parse_ss(&fixture("herdr/ss.txt")));
    assert_eq!(servers.len(), 1);
    assert_eq!(servers[0].host_tty, None);
}

#[test]
fn should_find_no_server_when_the_client_socket_is_not_listening() {
    let text: String = fixture("herdr/ss.txt")
        .lines()
        .filter(|l| !l.contains(" 1002 "))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(topology(&procs(), &parse_ss(&text)).is_empty());
}

#[test]
fn should_not_treat_the_server_as_its_own_client_when_it_has_a_tty() {
    let mut procs = procs();
    procs[0].tty = 99;
    procs.truncate(1);
    procs[0].sockets.push(1004);
    let servers = topology(&procs, &parse_ss(&fixture("herdr/ss.txt")));
    assert_eq!(servers[0].host_tty, None);
}

#[test]
fn should_find_no_server_when_no_herdr_process_holds_the_sockets() {
    assert!(topology(&[], &parse_ss(&fixture("herdr/ss.txt"))).is_empty());
    assert!(topology(&procs(), &[]).is_empty());
}

fn server(host_tty: Option<i32>) -> Server {
    Server {
        pid: 1,
        api: PathBuf::from("/x/herdr.sock"),
        host_tty,
    }
}

#[test]
fn should_publish_status_but_no_panes_when_the_server_has_no_host() {
    let mut scan = Scan::default();
    let found = vec![(herdr_pane("a", Some("claude"), "working"), 5)];
    build_scan(&server(None), found, &mut scan);
    assert!(scan.panes.is_empty());
    assert_eq!(scan.status.get(&5), Some(&1));
}

#[test]
fn should_publish_panes_with_a_host_hint_when_the_server_has_a_host() {
    let mut scan = Scan::default();
    let found = vec![
        (herdr_pane("a", Some("claude"), "idle"), 5),
        (herdr_pane("b", None, "unknown"), 6),
    ];
    build_scan(&server(Some(34817)), found, &mut scan);
    assert_eq!(scan.panes.len(), 2);
    assert_eq!(scan.panes[0].window, WindowHint::HostTty(34817));
    assert_eq!(scan.panes[0].terminal, Terminal::Herdr);
    assert_eq!(scan.status.len(), 1);
}

#[test]
fn should_keep_the_first_pane_when_two_panes_share_a_tty() {
    let mut scan = Scan::default();
    let found = vec![
        (herdr_pane("a", Some("claude"), "idle"), 5),
        (herdr_pane("b", Some("claude"), "working"), 5),
    ];
    build_scan(&server(Some(1)), found, &mut scan);
    assert_eq!(scan.panes.len(), 1);
    assert_eq!(scan.status.get(&5), Some(&2));
}

#[test]
fn should_route_through_the_host_pane_when_herdr_runs_in_wezterm() {
    let (host, host_tty) = wezterm_host(2448536);
    let inner = pane(900, WindowHint::HostTty(host_tty));
    let routes = join(&[host, inner], &windows());
    let route = &routes[&Location::Tty(900)];
    assert_eq!(route.chain.len(), 2);
    assert_eq!(route.chain[0].terminal, Terminal::WezTerm);
    assert_eq!(route.pane().terminal, Terminal::Herdr);
    assert_eq!(route.window.pid, 2448536);
    assert_eq!(routes.len(), 2);
}

#[test]
fn should_give_no_route_when_the_host_tty_is_unknown() {
    let (host, _) = wezterm_host(2448536);
    let inner = pane(900, WindowHint::HostTty(123456));
    let routes = join(&[host, inner], &windows());
    assert!(!routes.contains_key(&Location::Tty(900)));
}

#[test]
fn should_give_no_route_when_two_host_panes_share_the_tty() {
    let (host, host_tty) = wezterm_host(2448536);
    let inner = pane(900, WindowHint::HostTty(host_tty));
    let routes = join(&[host.clone(), host, inner], &windows());
    assert!(!routes.contains_key(&Location::Tty(900)));
}

#[test]
fn should_give_no_route_when_the_host_chain_is_a_cycle() {
    let a = pane(1, WindowHint::HostTty(2));
    let b = pane(2, WindowHint::HostTty(1));
    let me = pane(3, WindowHint::HostTty(3));
    assert!(join(&[a, b, me], &windows()).is_empty());
}

#[test]
fn should_route_a_three_pane_chain_but_not_a_four_pane_chain() {
    let (host, host_tty) = wezterm_host(2448536);
    let middle = pane(10, WindowHint::HostTty(host_tty));
    let inner = pane(11, WindowHint::HostTty(10));
    let deepest = pane(12, WindowHint::HostTty(11));
    let routes = join(&[host, middle, inner, deepest], &windows());
    assert_eq!(routes[&Location::Tty(11)].chain.len(), 3);
    assert!(!routes.contains_key(&Location::Tty(12)));
}

#[test]
fn should_give_no_route_when_the_outer_window_tag_is_duplicated() {
    let (host, host_tty) = wezterm_host(2450648);
    let inner = pane(900, WindowHint::HostTty(host_tty));
    assert!(join(&[host, inner], &windows()).is_empty());
}

#[test]
fn should_report_focused_only_when_every_pane_in_the_chain_is_focused() {
    let (host, host_tty) = wezterm_host(2448536);
    let inner = pane(900, WindowHint::HostTty(host_tty));
    let focused = |host_focused: bool, inner_focused: bool| -> bool {
        let mut host = host.clone();
        let mut inner = inner.clone();
        host.focused = host_focused;
        inner.focused = inner_focused;
        let mut route: Route = join(&[host, inner], &windows())
            .remove(&Location::Tty(900))
            .unwrap();
        route.window.focused = true;
        route.focused()
    };
    assert!(focused(true, true));
    assert!(!focused(false, true));
    assert!(!focused(true, false));
}

fn herdr_handle(socket: &Path) -> PaneHandle {
    PaneHandle::Herdr {
        socket: socket.to_path_buf(),
        pane: "p_1".into(),
    }
}

#[test]
fn should_send_pane_focus_when_activating_a_herdr_pane() {
    let rt = runtime();
    rt.block_on(async {
        let fake = serve(ok(json!({"type": "ok"})));
        Terminal::Herdr
            .activate(&herdr_handle(&fake.path))
            .await
            .unwrap();
        let requests = fake.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        let request: Value = serde_json::from_str(&requests[0]).unwrap();
        assert_eq!(request["method"], "pane.focus");
        assert_eq!(request["params"]["pane_id"], "p_1");
    });
}

#[test]
fn should_return_an_error_when_herdr_replies_with_an_error() {
    let rt = runtime();
    rt.block_on(async {
        let reply =
            json!({"id": "switchboard", "error": {"code": "pane_not_found", "message": "gone"}});
        let fake = serve(Some(reply.to_string()));
        let err = Terminal::Herdr
            .activate(&herdr_handle(&fake.path))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("pane_not_found"));
    });
}

#[test]
fn should_return_an_error_when_herdr_reply_is_malformed() {
    let rt = runtime();
    rt.block_on(async {
        for bad in ["not json {", "{}", "{\"result\":null}", "[1,2]", ""] {
            let fake = serve(Some(bad.into()));
            let result = Terminal::Herdr.activate(&herdr_handle(&fake.path)).await;
            assert!(result.is_err(), "{bad:?}");
        }
    });
}

#[test]
fn should_return_an_error_when_the_herdr_socket_is_missing() {
    let rt = runtime();
    let handle = herdr_handle(&socket_path());
    assert!(rt.block_on(Terminal::Herdr.activate(&handle)).is_err());
    assert!(rt.block_on(Terminal::Herdr.is_active(&handle)).is_err());
}

#[test]
fn should_time_out_when_the_herdr_server_never_replies() {
    let rt = runtime();
    rt.block_on(async {
        let fake = serve(None);
        let start = Instant::now();
        assert!(
            Terminal::Herdr
                .activate(&herdr_handle(&fake.path))
                .await
                .is_err()
        );
        assert!(start.elapsed() < Duration::from_secs(4));
    });
}

#[test]
fn should_report_active_when_the_listed_pane_is_focused() {
    let rt = runtime();
    rt.block_on(async {
        let fake = serve(ok(json_fixture("herdr/pane_list.json")));
        let handle = |id: &str| PaneHandle::Herdr {
            socket: fake.path.clone(),
            pane: id.into(),
        };
        assert!(Terminal::Herdr.is_active(&handle("p_1")).await.unwrap());
        assert!(!Terminal::Herdr.is_active(&handle("p_2")).await.unwrap());
        assert!(
            !Terminal::Herdr
                .is_active(&handle("p_missing"))
                .await
                .unwrap()
        );
    });
}

#[test]
fn should_refuse_to_activate_when_the_handle_belongs_to_another_terminal() {
    let rt = runtime();
    let handle = PaneHandle::WezTerm {
        socket: None,
        gui: None,
        window: 0,
        pane: 0,
    };
    assert!(rt.block_on(Terminal::Herdr.activate(&handle)).is_err());
    assert!(rt.block_on(Terminal::Herdr.is_active(&handle)).is_err());
}

fn process(pid: i32, tty: i32) -> Process {
    Process {
        pid,
        ppid: 1,
        tty,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Running,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

fn detect(board: &mut Switchboard, pid: i32, tty: i32, at: i64) {
    board.apply(Event {
        at,
        kind: EventKind::ProcessDetect(process(pid, tty)),
    });
}

fn herdr_event(at: i64, entries: &[(i32, u8)]) -> Event {
    Event {
        at,
        kind: EventKind::StatusClaims(switchboard::model::events::StatusClaims {
            source: "herdr",
            claims: entries
                .iter()
                .map(|(tty, status)| (Location::Tty(*tty), Status::from_u8(*status)))
                .collect(),
        }),
    }
}

fn working_hook(at: i64, session: &str) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(process(1, 5).process_key().into()),
            session: session.into(),
            writer: String::new(),
            correlation: None,
            action: Action::RunStart,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

fn status(board: &Switchboard) -> Status {
    board.agents().next().unwrap().spans.status()
}

#[test]
fn should_report_herdr_status_when_hooks_disagree() {
    let mut board = Switchboard::new();
    detect(&mut board, 1, 5, 10);
    assert!(board.apply(working_hook(20, "s")));
    assert_eq!(status(&board), Status::Working);
    assert!(board.apply(herdr_event(30, &[(5, herdr::IDLE)])));
    assert_eq!(status(&board), Status::Idle);
    assert!(board.apply(herdr_event(40, &[(5, herdr::BLOCKED)])));
    assert_eq!(status(&board), Status::Permission);
}

#[test]
fn should_fall_back_to_hooks_when_herdr_releases_the_pane() {
    let mut board = Switchboard::new();
    detect(&mut board, 1, 5, 10);
    board.apply(working_hook(20, "s"));
    board.apply(herdr_event(30, &[(5, herdr::IDLE)]));
    assert!(board.apply(herdr_event(40, &[])));
    assert_eq!(status(&board), Status::Working);
}

#[test]
fn should_ignore_herdr_status_when_it_names_another_tty() {
    let mut board = Switchboard::new();
    detect(&mut board, 1, 5, 10);
    assert!(!board.apply(herdr_event(30, &[(6, herdr::BLOCKED)])));
    assert_eq!(status(&board), Status::Unknown);
}

#[test]
fn should_not_change_anything_when_the_same_herdr_status_repeats() {
    let mut board = Switchboard::new();
    detect(&mut board, 1, 5, 10);
    assert!(board.apply(herdr_event(30, &[(5, herdr::WORKING)])));
    assert!(!board.apply(herdr_event(31, &[(5, herdr::WORKING)])));
}

#[test]
fn should_apply_herdr_status_when_the_process_is_detected_after_the_snapshot() {
    let mut board = Switchboard::new();
    board.apply(herdr_event(5, &[(5, herdr::BLOCKED)]));
    detect(&mut board, 1, 5, 10);
    assert_eq!(status(&board), Status::Permission);
}

#[test]
fn should_close_the_herdr_span_when_the_process_dies() {
    let mut board = Switchboard::new();
    detect(&mut board, 1, 5, 10);
    board.apply(herdr_event(30, &[(5, herdr::WORKING)]));
    let key = process(1, 5).process_key();
    assert!(board.apply(Event {
        at: 50,
        kind: EventKind::ProcessDeath(key)
    }));
    let spans = &board.agents().next().unwrap().spans;
    assert_eq!(spans.status(), Status::Unknown);
    assert_eq!(spans.claimed[0].end, Some(50));
    assert!(!board.apply(herdr_event(60, &[(5, herdr::IDLE)])));
}

#[test]
fn should_project_herdr_status_over_hook_status_when_building_history() {
    let mut board = Switchboard::new();
    detect(&mut board, 1, 5, 10);
    board.apply(working_hook(20, "s"));
    board.apply(herdr_event(30, &[(5, herdr::IDLE)]));
    board.apply(herdr_event(40, &[]));
    let spans = &board.agents().next().unwrap().spans;
    let runs: Vec<_> = spans
        .settled
        .iter()
        .chain(&spans.hot)
        .map(|r| (r.start, r.status as u8))
        .collect();
    assert_eq!(runs, [(10, 0), (20, 1), (30, 2), (40, 1)]);
}

#[test]
fn should_keep_herdr_status_out_of_the_event_log() {
    let event = herdr_event(1, &[(5, herdr::WORKING)]);
    assert!(wire::encode(&event).is_err());
}
