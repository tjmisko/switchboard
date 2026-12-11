// These tests drive a fake Hyprland compositor, and Hyprland exists only on Linux.
#![cfg(target_os = "linux")]

mod common;

use std::{
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};
use switchboard::{
    harness::Harness,
    model::live::{LiveView, Target},
    nav,
    process::{ProcessKey, boot_id},
    remote::{self, Link, Msg},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixListener,
    sync::{mpsc, watch},
};

// Every test here replaces PATH and the runtime directory, so they run one at a time.
static LOCK: Mutex<()> = Mutex::new(());

// The daemon keeps the last good wezterm pane list per GUI pid for 10 s in a process-wide
// table. One GUI pid per test keeps a refresh that fails under load from serving the
// previous test's panes.
static NEXT_GUI: AtomicU32 = AtomicU32::new(4242);

const VARS: [&str; 7] = [
    "PATH",
    "XDG_RUNTIME_DIR",
    "HYPRLAND_INSTANCE_SIGNATURE",
    "SWAYSOCK",
    "I3SOCK",
    "NIRI_SOCKET",
    "DISPLAY",
];

const PTY_CHILD: &str = "import os, pty, fcntl, termios, time
_, slave = pty.openpty()
parent = os.getpid()
if os.fork() == 0:
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
    print(os.getpid(), os.ttyname(slave), flush=True)
    while os.getppid() == parent:
        time.sleep(0.2)
    os._exit(0)
time.sleep(120)
";

struct Session {
    gui: u32,
    dir: PathBuf,
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    children: Vec<Child>,
    _guard: std::sync::MutexGuard<'static, ()>,
}

struct Agent {
    gui: u32,
    key: ProcessKey,
    tty: i32,
    tty_name: String,
}

impl Session {
    fn new(name: &str) -> Session {
        let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = common::scratch(format!(
            "switchboard-navserve-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("hypr/sig")).unwrap();
        let saved = VARS.iter().map(|v| (*v, std::env::var_os(v))).collect();
        // Safe: LOCK serializes every test in this binary.
        unsafe {
            for var in VARS {
                std::env::remove_var(var);
            }
            std::env::set_var("PATH", &dir);
            std::env::set_var("XDG_RUNTIME_DIR", &dir);
            std::env::set_var("HYPRLAND_INSTANCE_SIGNATURE", "sig");
        }
        Session {
            gui: NEXT_GUI.fetch_add(1, Ordering::Relaxed),
            dir,
            saved,
            children: Vec::new(),
            _guard: guard,
        }
    }

    fn agent(&mut self) -> Agent {
        let mut child = Command::new("/usr/bin/python3")
            .args(["-c", PTY_CHILD])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        self.children.push(child);
        let (pid, tty_name) = line.trim().split_once(' ').unwrap();
        let pid: i32 = pid.parse().unwrap();
        let stat = switchboard::sys::stat(pid).unwrap().unwrap();
        Agent {
            gui: self.gui,
            key: ProcessKey {
                pid,
                starttime: stat.starttime,
                boot: boot_id(),
            },
            tty: stat.tty,
            tty_name: tty_name.into(),
        }
    }

    fn script(&self, name: &str, body: &str) {
        let path = self.dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\nPATH=/usr/bin:/bin\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn log(&self, name: &str) -> Vec<String> {
        std::fs::read_to_string(self.dir.join(name))
            .unwrap_or_default()
            .lines()
            .map(String::from)
            .collect()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        for child in &mut self.children {
            let _ = child.kill();
            let _ = child.wait();
        }
        // Safe: LOCK is still held until this struct finishes dropping.
        unsafe {
            for (var, value) in &self.saved {
                match value {
                    Some(v) => std::env::set_var(var, v),
                    None => std::env::remove_var(var),
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn target(agent: &Agent) -> Target {
    Target {
        key: agent.key.into(),
        location: Some(switchboard::model::location::Location::Tty(agent.tty)),
        title: String::new(),
        project: String::new(),
        session: None,
        observed_at: 0,
        status: switchboard::model::status::Status::Idle,
        suspended: false,
        status_since: 0,
        harness: Harness::Claude,
        cwd: None,
        children: 0,
        children_seen: 0,
        place: None,
        provider: None,
        model: None,
        subagents: Vec::new(),
        waiting_on: Vec::new(),
        services: Vec::new(),
        parent: None,
    }
}

// One wezterm GUI (pid `Session::gui`) with one single-pane window per agent. Pane ids start at 10.
fn desktop(session: &Session, agents: &[&Agent], activate_seconds: &str) {
    let panes: Vec<_> = agents
        .iter()
        .enumerate()
        .map(|(i, a)| {
            serde_json::json!({"tty_name": a.tty_name, "pane_id": 10 + i, "window_id": i, "is_active": true})
        })
        .collect();
    let log = session.dir.join("activate.log");
    session.script(
        "wezterm",
        &format!(
            "case \"$*\" in\n*list-clients*) echo '[]';;\n*activate-pane*) echo \"$*\" >> {}; sleep {activate_seconds};;\n*list*) cat <<'EOF'\n{}\nEOF\n;;\nesac",
            log.display(),
            serde_json::Value::Array(panes)
        ),
    );
}

fn clients(agents: &[&Agent]) -> String {
    clients_focusing(agents, None)
}

fn clients_focusing(agents: &[&Agent], focused: Option<usize>) -> String {
    let clients: Vec<_> = (0..agents.len())
        .map(|i| {
            serde_json::json!({
                "address": format!("0x{}", i + 1), "pid": agents[i].gui, "mapped": true,
                "class": "org.wezfurlong.wezterm", "title": format!("t [sbw:{}:{i}]", agents[i].gui),
                "workspace": {"id": 1}, "at": [0, 0], "focusHistoryID": if focused == Some(i) { 0 } else { 5 },
            })
        })
        .collect();
    serde_json::Value::Array(clients).to_string()
}

struct Compositor {
    events: mpsc::UnboundedSender<String>,
    clients: Arc<Mutex<String>>,
}

impl Compositor {
    fn set_clients(&self, clients: String) {
        *self.clients.lock().unwrap() = clients;
    }

    fn activate(&self, window: usize) {
        self.events
            .send(format!("activewindowv2>>{}\n", window + 1))
            .unwrap();
    }
}

fn compositor(rt: &tokio::runtime::Runtime, session: &Session, clients: String) -> Compositor {
    let dir = session.dir.join("hypr/sig");
    std::fs::write(
        dir.join("hyprland.lock"),
        format!("{}\nwayland-1\n", std::process::id()),
    )
    .unwrap();
    let (requests, events) = {
        let _enter = rt.enter();
        (
            UnixListener::bind(dir.join(".socket.sock")).unwrap(),
            UnixListener::bind(dir.join(".socket2.sock")).unwrap(),
        )
    };
    let focus_log = session.dir.join("focus.log");
    let clients = Arc::new(Mutex::new(clients));
    let served = clients.clone();
    rt.spawn(async move {
        loop {
            let Ok((mut stream, _)) = requests.accept().await else {
                return;
            };
            let mut buf = vec![0u8; 4096];
            let Ok(n) = stream.read(&mut buf).await else {
                continue;
            };
            let request = String::from_utf8_lossy(&buf[..n]).to_string();
            if request == "j/clients" {
                let body = served.lock().unwrap().clone();
                let _ = stream.write_all(body.as_bytes()).await;
                continue;
            }
            if let Some(address) = request.split("address:").nth(1) {
                let address = address.trim_end_matches(['"', ' ', '}', ')']);
                let line = format!("{address}\n");
                let mut log = std::fs::read_to_string(&focus_log).unwrap_or_default();
                log.push_str(&line);
                std::fs::write(&focus_log, log).unwrap();
            }
            let _ = stream.write_all(b"ok").await;
        }
    });
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    rt.spawn(async move {
        let Ok((mut stream, _)) = events.accept().await else {
            return;
        };
        while let Some(line) = rx.recv().await {
            let _ = stream.write_all(line.as_bytes()).await;
        }
    });
    Compositor {
        events: tx,
        clients,
    }
}

struct Daemon {
    socket: PathBuf,
    focused: watch::Receiver<Option<switchboard::model::agents::AgentKey>>,
    _events: mpsc::Sender<switchboard::Event>,
    _views: watch::Sender<Arc<LiveView>>,
}

fn daemon(rt: &tokio::runtime::Runtime, session: &Session, agents: &[&Agent]) -> Daemon {
    let link = {
        let _enter = rt.enter();
        remote::start(Vec::new()).0
    };
    daemon_with_link(rt, session, agents, link)
}

fn daemon_with_link(
    rt: &tokio::runtime::Runtime,
    session: &Session,
    agents: &[&Agent],
    link: Link,
) -> Daemon {
    let socket = session.dir.join("nav.sock");
    let listener = {
        let _enter = rt.enter();
        switchboard::ipc::bind_commands(&socket).unwrap()
    };
    let view = LiveView {
        version: 1,
        generated_at: 0,
        targets: agents.iter().map(|a| target(a)).collect(),
        omitted: 0,
    };
    let (views, views_rx) = watch::channel(Arc::new(view));
    let (focused_tx, focused) = watch::channel(None);
    let (events, _unused) = mpsc::channel(64);
    let (queries, _unused_queries) = mpsc::channel(8);
    let (focus_edge, _edges) = watch::channel(switchboard::model::events::Focus::None);
    let (samples, _samples_rx) = watch::channel(Arc::new(nav::PaneSample::empty()));
    let publish = nav::Publish {
        focused: focused_tx,
        focus_edge,
        samples,
    };
    rt.spawn(nav::serve(
        listener,
        views_rx,
        publish,
        events.downgrade(),
        queries,
        link,
        Default::default(),
    ));
    Daemon {
        socket,
        focused,
        _events: events,
        _views: views,
    }
}

async fn wait_for_routes(socket: &Path, count: u64) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if let Ok(metrics) = nav::client(socket, "metrics").await
            && let Ok(metrics) = serde_json::from_str::<serde_json::Value>(&metrics)
            && metrics["route_count"].as_u64() == Some(count)
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("routes never appeared");
}

fn focus_command(agent: &Agent) -> String {
    format!("focus {}:{}", agent.key.pid, agent.key.starttime)
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn should_answer_unknown_command_when_a_raw_client_sends_bar() {
    let session = Session::new("bar");
    let rt = runtime();
    let daemon = daemon(&rt, &session, &[]);
    rt.block_on(async {
        let reply = nav::client(&daemon.socket, "bar").await.unwrap();
        assert_eq!(reply, "error: target unavailable or unknown command\n");
    });
    rt.shutdown_background();
}

#[test]
fn should_answer_no_desktop_session_when_a_focus_arrives_before_a_desktop_is_found() {
    let mut session = Session::new("nodesktop");
    let first = session.agent();
    // Safe: LOCK serializes every test in this binary.
    unsafe { std::env::remove_var("HYPRLAND_INSTANCE_SIGNATURE") };
    let rt = runtime();
    let daemon = daemon(&rt, &session, &[&first]);
    rt.block_on(async {
        let reply = nav::client(&daemon.socket, &focus_command(&first))
            .await
            .unwrap();
        assert_eq!(reply, "error: no desktop session yet\n");
    });
    rt.shutdown_background();
}

#[test]
fn should_confirm_focus_from_the_compositor_event_when_pane_activation_is_still_running() {
    let mut session = Session::new("event");
    let first = session.agent();
    desktop(&session, &[&first], "0.6");
    let rt = runtime();
    let compositor = compositor(&rt, &session, clients(&[&first]));
    let mut daemon = daemon(&rt, &session, &[&first]);
    rt.block_on(async {
        wait_for_routes(&daemon.socket, 1).await;
        let socket = daemon.socket.clone();
        let command = focus_command(&first);
        let reply = tokio::spawn(async move { nav::client(&socket, &command).await });
        tokio::time::sleep(Duration::from_millis(150)).await;
        compositor.activate(0);
        let confirmed =
            tokio::time::timeout(Duration::from_millis(300), daemon.focused.changed()).await;
        assert!(
            confirmed.is_ok(),
            "the event arm stayed blocked behind dispatch"
        );
        assert_eq!(*daemon.focused.borrow(), Some(first.key.into()));
        assert!(!reply.is_finished(), "dispatch should still be running");
        assert_eq!(reply.await.unwrap().unwrap(), "ok\n");
        let metrics = nav::client(&daemon.socket, "metrics").await.unwrap();
        let metrics: serde_json::Value = serde_json::from_str(&metrics).unwrap();
        assert_eq!(metrics["failures"], 0);
        assert_eq!(metrics["superseded"], 0);
        assert!(metrics["samples"][0]["verified_us"].is_u64());
    });
    rt.shutdown_background();
}

#[test]
fn should_keep_the_final_focus_on_the_last_command_when_commands_arrive_during_a_slow_dispatch() {
    let mut session = Session::new("burst");
    let first = session.agent();
    let second = session.agent();
    desktop(&session, &[&first, &second], "0.5");
    let rt = runtime();
    let _compositor = compositor(&rt, &session, clients(&[&first, &second]));
    let daemon = daemon(&rt, &session, &[&first, &second]);
    rt.block_on(async {
        wait_for_routes(&daemon.socket, 2).await;
        let mut replies = Vec::new();
        for agent in [&first, &second, &first] {
            let socket = daemon.socket.clone();
            let command = focus_command(agent);
            replies.push(tokio::spawn(
                async move { nav::client(&socket, &command).await },
            ));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let started = Instant::now();
        let metrics = nav::client(&daemon.socket, "metrics").await.unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "the loop should answer while dispatches are running"
        );
        let metrics: serde_json::Value = serde_json::from_str(&metrics).unwrap();
        assert_eq!(metrics["samples"].as_array().unwrap().len(), 0);
        for reply in replies {
            assert_eq!(reply.await.unwrap().unwrap(), "ok\n");
        }
        assert_eq!(*daemon.focused.borrow(), Some(first.key.into()));
        let metrics = nav::client(&daemon.socket, "metrics").await.unwrap();
        let metrics: serde_json::Value = serde_json::from_str(&metrics).unwrap();
        let pids: Vec<_> = metrics["samples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["pid"].as_i64().unwrap())
            .collect();
        let expected = [first.key.pid, second.key.pid, first.key.pid].map(i64::from);
        assert_eq!(pids, expected);
        assert_eq!(metrics["max_queue"], 3);
    });
    let activations: Vec<_> = session
        .log("activate.log")
        .iter()
        .map(|l| l.rsplit(' ').next().unwrap().to_string())
        .collect();
    assert_eq!(activations, ["10", "11", "10"]);
    assert_eq!(session.log("focus.log"), ["0x1", "0x2", "0x1"]);
    rt.shutdown_background();
}

#[test]
fn should_keep_the_next_cursor_on_the_latest_target_when_compositor_events_land_mid_burst() {
    let mut session = Session::new("cursor");
    let first = session.agent();
    let second = session.agent();
    let third = session.agent();
    desktop(&session, &[&first, &second, &third], "0.5");
    let rt = runtime();
    let compositor = compositor(&rt, &session, clients(&[&first, &second, &third]));
    let mut daemon = daemon(&rt, &session, &[&first, &second, &third]);
    rt.block_on(async {
        wait_for_routes(&daemon.socket, 3).await;
        compositor.activate(0);
        tokio::time::timeout(Duration::from_secs(5), daemon.focused.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*daemon.focused.borrow(), Some(first.key.into()));
        let mut replies = Vec::new();
        for _ in 0..3 {
            let socket = daemon.socket.clone();
            replies.push(tokio::spawn(
                async move { nav::client(&socket, "next").await },
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        compositor.activate(1);
        for reply in replies {
            assert_eq!(reply.await.unwrap().unwrap(), "ok\n");
        }
        assert_eq!(nav::client(&daemon.socket, "next").await.unwrap(), "ok\n");
    });
    let activations: Vec<_> = session
        .log("activate.log")
        .iter()
        .map(|l| l.rsplit(' ').next().unwrap().to_string())
        .collect();
    assert_eq!(activations, ["11", "12", "10", "11"]);
    rt.shutdown_background();
}

#[test]
fn should_keep_the_next_cursor_on_the_latest_target_when_pane_state_lands_mid_burst() {
    let mut session = Session::new("panestate");
    let first = session.agent();
    let second = session.agent();
    let third = session.agent();
    desktop(&session, &[&first, &second, &third], "0.5");
    let rt = runtime();
    let compositor = compositor(&rt, &session, clients(&[&first, &second, &third]));
    let mut daemon = daemon(&rt, &session, &[&first, &second, &third]);
    rt.block_on(async {
        wait_for_routes(&daemon.socket, 3).await;
        compositor.activate(0);
        tokio::time::timeout(Duration::from_secs(5), daemon.focused.changed())
            .await
            .unwrap()
            .unwrap();
        let mut replies = Vec::new();
        for _ in 0..3 {
            let socket = daemon.socket.clone();
            replies.push(tokio::spawn(
                async move { nav::client(&socket, "next").await },
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        assert_eq!(
            nav::client(
                &daemon.socket,
                &format!("pane-state {} 1 11 true", first.gui)
            )
            .await
            .unwrap(),
            "ok\n"
        );
        for reply in replies {
            assert_eq!(reply.await.unwrap().unwrap(), "ok\n");
        }
        assert_eq!(nav::client(&daemon.socket, "next").await.unwrap(), "ok\n");
    });
    let activations: Vec<_> = session
        .log("activate.log")
        .iter()
        .map(|l| l.rsplit(' ').next().unwrap().to_string())
        .collect();
    assert_eq!(activations, ["11", "12", "10", "11"]);
    rt.shutdown_background();
}

#[test]
fn should_report_pane_focus_latency_in_metrics_when_pane_state_carries_seen_ms() {
    let mut session = Session::new("panelatency");
    let first = session.agent();
    desktop(&session, &[&first], "0");
    let rt = runtime();
    let _compositor = compositor(&rt, &session, clients(&[&first]));
    let daemon = daemon(&rt, &session, &[&first]);
    rt.block_on(async {
        wait_for_routes(&daemon.socket, 1).await;
        let first_pane = format!("pane-state {} 1 10 true", first.gui);
        assert_eq!(
            nav::client(&daemon.socket, &first_pane).await.unwrap(),
            "ok\n"
        );
        let seen_ms = switchboard::counters::unix_ms(std::time::SystemTime::now()) - 300;
        let command = format!("pane-state {} 1 11 true {seen_ms}", first.gui);
        assert_eq!(nav::client(&daemon.socket, &command).await.unwrap(), "ok\n");
        let metrics = nav::client(&daemon.socket, "metrics").await.unwrap();
        let metrics: serde_json::Value = serde_json::from_str(&metrics).unwrap();
        let pane = &metrics["focus_latency"]["pane"];
        assert!(pane["changes"].as_u64().unwrap() >= 1, "{pane}");
        assert!(pane["samples"].as_u64().unwrap() >= 1, "{pane}");
        assert!(pane["max_us"].as_u64().unwrap() >= 300_000, "{pane}");
        assert!(pane["last_at_ms"].as_u64().unwrap() >= seen_ms, "{pane}");
        assert!(metrics["focus_latency"]["window"]["changes"].is_u64());
    });
    rt.shutdown_background();
}

#[test]
fn should_keep_the_next_cursor_on_the_latest_target_when_a_map_refresh_lands_mid_burst() {
    let mut session = Session::new("refresh");
    let first = session.agent();
    let second = session.agent();
    let third = session.agent();
    let all = [&first, &second, &third];
    desktop(&session, &all, "0.6");
    let rt = runtime();
    let compositor = compositor(&rt, &session, clients_focusing(&all, Some(0)));
    let mut daemon = daemon(&rt, &session, &all);
    rt.block_on(async {
        wait_for_routes(&daemon.socket, 3).await;
        compositor.activate(0);
        tokio::time::timeout(Duration::from_secs(5), daemon.focused.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*daemon.focused.borrow(), Some(first.key.into()));
        let mut replies = Vec::new();
        for _ in 0..6 {
            let socket = daemon.socket.clone();
            replies.push(tokio::spawn(
                async move { nav::client(&socket, "next").await },
            ));
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        compositor.set_clients(clients_focusing(&all, Some(1)));
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(
            replies.iter().any(|r| !r.is_finished()),
            "the burst should still be running"
        );
        for reply in replies {
            assert_eq!(reply.await.unwrap().unwrap(), "ok\n");
        }
        assert_eq!(nav::client(&daemon.socket, "next").await.unwrap(), "ok\n");
    });
    let activations: Vec<_> = session
        .log("activate.log")
        .iter()
        .map(|l| l.rsplit(' ').next().unwrap().to_string())
        .collect();
    assert_eq!(activations, ["11", "12", "10", "11", "12", "10", "11"]);
    rt.shutdown_background();
}

#[test]
fn should_reply_in_command_order_when_an_instant_error_follows_a_slow_success() {
    let mut session = Session::new("order");
    let first = session.agent();
    let second = session.agent();
    let unrouted = session.agent();
    desktop(
        &session,
        &[&first, &second],
        "$(case \"$*\" in (*' 10') echo 0.5;; (*) echo 0;; esac)",
    );
    let rt = runtime();
    let compositor = compositor(&rt, &session, clients(&[&first, &second]));
    let daemon = daemon(&rt, &session, &[&first, &second, &unrouted]);
    rt.block_on(async {
        wait_for_routes(&daemon.socket, 2).await;
        let mut replies = Vec::new();
        for agent in [&first, &unrouted, &second, &unrouted] {
            let socket = daemon.socket.clone();
            let command = focus_command(agent);
            replies.push(tokio::spawn(async move {
                nav::client(&socket, &command).await.unwrap()
            }));
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        let mut finished = Vec::new();
        for reply in replies {
            finished.push(reply.await.unwrap());
        }
        assert_eq!(finished[0], "ok\n");
        assert_eq!(finished[2], "ok\n");
        assert!(finished[1].starts_with("error:") && finished[3].starts_with("error:"));
        compositor.activate(1);
        let end = Instant::now() + Duration::from_secs(10);
        let metrics = loop {
            let metrics = nav::client(&daemon.socket, "metrics").await.unwrap();
            let metrics: serde_json::Value = serde_json::from_str(&metrics).unwrap();
            if metrics["samples"].as_array().unwrap().len() == 2 || Instant::now() > end {
                break metrics;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        let pids: Vec<_> = metrics["samples"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["pid"].as_i64().unwrap())
            .collect();
        assert_eq!(pids, [first.key.pid, second.key.pid].map(i64::from));
    });
    rt.shutdown_background();
}

#[test]
fn should_answer_other_commands_when_a_pane_bind_is_waiting_on_the_hub() {
    let mut session = Session::new("bind");
    let first = session.agent();
    desktop(&session, &[&first], "0");
    let rt = runtime();
    let _compositor = compositor(&rt, &session, clients(&[&first]));
    let (hub, mut inbox) = mpsc::channel(64);
    let (_view_tx, view) = watch::channel(Arc::new(Default::default()));
    rt.spawn(async move {
        while let Some(message) = inbox.recv().await {
            let Msg::Bind { reply, .. } = message else {
                continue;
            };
            tokio::time::sleep(Duration::from_secs(1)).await;
            let _ = reply.send(Ok(()));
        }
    });
    let daemon = daemon_with_link(&rt, &session, &[&first], Link { hub, view });
    rt.block_on(async {
        wait_for_routes(&daemon.socket, 1).await;
        let socket = daemon.socket.clone();
        let command = format!("pane-bind box:x {} 0 10", first.gui);
        let bind = tokio::spawn(async move { nav::client(&socket, &command).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        let started = Instant::now();
        let metrics = nav::client(&daemon.socket, "metrics").await.unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "the loop should answer while pane-bind waits"
        );
        assert!(serde_json::from_str::<serde_json::Value>(&metrics).is_ok());
        assert!(
            !bind.is_finished(),
            "pane-bind should still be waiting on the hub"
        );
        assert_eq!(bind.await.unwrap().unwrap(), "ok\n");
    });
    rt.shutdown_background();
}
