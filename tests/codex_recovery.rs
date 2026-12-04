// Helpers for the Linux-only socket-owner test are unused elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]
mod common;

use serde_json::json;
#[cfg(feature = "history")]
use switchboard::journal;
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    codex::recovery,
    model::events::{Action, Event, EventKind, Hook, Snapshot},
    model::live::{LiveView, Target},
    process::ProcessKey,
    wire,
};

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 7,
        boot: 1,
    }
}

fn detect(pid: i32) -> Event {
    Event {
        at: 1,
        kind: EventKind::ProcessDetect(Process {
            pid,
            ppid: 1,
            tty: pid,
            harness: Harness::Codex,
            cwd: Some("/tmp/shared-project".into()),
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 7,
            boot: 1,
            parent: None,
        }),
    }
}

fn hook(pid: Option<i32>, session: &str, action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: pid.map(key).map(Into::into),
            session: session.into(),
            writer: String::new(),
            correlation: None,
            action,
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

fn recovered(
    pid: i32,
    session: &str,
    previous: Option<&str>,
    since: i64,
    at: i64,
    status: u8,
) -> Event {
    Event {
        at,
        kind: EventKind::SessionSnapshot(Snapshot {
            key: key(pid).into(),
            session: session.into(),
            previous: previous.map(str::to_owned),
            since,
            status: Status::from_u8(status),
            user_input: false,
        }),
    }
}

fn board() -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(detect(42));
    board.apply(detect(43));
    board
}

fn state(board: &Switchboard, pid: i32) -> (Option<&str>, u8) {
    let agent = board
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == pid))
        .unwrap();
    (
        agent.session.as_deref(),
        agent.spans.status_underlying() as u8,
    )
}

#[test]
fn recovers_the_proven_terminal_when_two_clients_share_a_directory() {
    let mut b = board();
    b.apply(hook(None, "a", Action::SessionStart, 3));
    b.apply(hook(None, "a", Action::RunStart, 4));
    assert_eq!(state(&b, 42), (None, 0));
    assert!(b.apply(recovered(42, "a", None, 10, 20, 2)));
    assert_eq!(state(&b, 42), (Some("a"), 2));
    assert_eq!(state(&b, 43), (None, 0));
    let a = b
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    assert!(a.spans.activity.is_empty());
    assert_eq!(a.session_started_at, 1);
}

#[test]
fn replays_buffered_hooks_only_inside_the_observed_interval_with_original_times() {
    let mut b = board();
    b.apply(hook(None, "a", Action::RunStart, 3));
    b.apply(hook(None, "a", Action::RunStart, 12));
    b.apply(hook(None, "a", Action::RunEnd, 18));
    b.apply(recovered(42, "a", None, 10, 20, 2));
    let a = b
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    assert_eq!(a.spans.activity.len(), 1);
    assert_eq!(
        (a.spans.activity[0].start, a.spans.activity[0].end),
        (12, Some(18))
    );
}

#[test]
fn a_buffered_new_turn_wins_over_an_older_idle_snapshot() {
    let mut b = board();
    b.apply(hook(None, "a", Action::RunStart, 30));
    b.apply(recovered(42, "a", None, 10, 20, 2));
    assert_eq!(state(&b, 42), (Some("a"), 1));
}

#[test]
fn a_new_turn_and_session_switch_invalidate_stale_snapshots() {
    let mut b = board();
    b.apply(hook(Some(42), "a", Action::RunStart, 5));
    b.apply(hook(None, "a", Action::RunStart, 30));
    b.apply(recovered(42, "a", Some("a"), 10, 20, 2));
    assert_eq!(state(&b, 42), (Some("a"), 1));
    b.apply(hook(Some(42), "b", Action::RunStart, 40));
    assert!(!b.apply(recovered(42, "a", Some("a"), 10, 20, 2)));
    b.apply(hook(Some(42), "a", Action::RunStart, 50));
    assert!(!b.apply(recovered(42, "a", Some("a"), 10, 20, 2)));
    assert_eq!(state(&b, 42), (Some("a"), 1));
}

#[test]
fn a_late_close_cannot_establish_or_replace_a_binding() {
    for action in [
        Action::SessionEnd,
        Action::RunEnd,
        Action::RunFailed,
        Action::RunLimited,
        Action::AttentionClear,
    ] {
        let mut b = board();
        assert!(!b.apply(hook(Some(42), "old", action, 10)));
        assert_eq!(state(&b, 42), (None, 0));
    }
    let mut b = board();
    b.apply(recovered(42, "new", None, 10, 20, 1));
    assert!(!b.apply(hook(Some(42), "old", Action::SessionEnd, 30)));
    assert_eq!(state(&b, 42), (Some("new"), 1));
}

#[test]
fn dead_and_reused_processes_reject_an_old_resolution() {
    let mut b = board();
    b.apply(Event {
        at: 15,
        kind: EventKind::ProcessDeath(key(42)),
    });
    assert!(!b.apply(recovered(42, "a", None, 10, 20, 2)));
    let mut replacement = detect(42);
    if let EventKind::ProcessDetect(p) = &mut replacement.kind {
        p.starttime = 8;
    }
    b.apply(replacement);
    assert!(!b.apply(recovered(42, "a", None, 10, 20, 2)));
    assert!(
        b.agents()
            .find(|a| a.process().is_some_and(|p| p.starttime == 8))
            .unwrap()
            .session
            .is_none()
    );
}

#[test]
fn a_thread_moved_to_another_terminal_invalidates_a_stale_resolution() {
    let mut b = board();
    b.apply(hook(Some(43), "a", Action::RunStart, 30));
    assert!(!b.apply(recovered(42, "a", None, 10, 20, 2)));
    assert_eq!(state(&b, 42), (None, 0));
    assert_eq!(state(&b, 43), (Some("a"), 1));
}

#[test]
fn snapshot_clears_old_approval_and_preserves_usage_limit() {
    let mut b = board();
    b.apply(hook(Some(42), "a", Action::RunStart, 5));
    b.apply(hook(None, "a", Action::AttentionRaise, 6));
    b.apply(recovered(42, "a", Some("a"), 10, 20, 1));
    assert_eq!(state(&b, 42), (Some("a"), 1));
    b.apply(hook(None, "a", Action::RunLimited, 25));
    b.apply(recovered(42, "a", Some("a"), 30, 40, 2));
    assert_eq!(state(&b, 42), (Some("a"), 6));
}

#[test]
fn waiting_for_user_input_survives_the_wire_and_restart() {
    let mut b = board();
    let mut event = recovered(42, "a", None, 10, 20, 3);
    if let EventKind::SessionSnapshot(s) = &mut event.kind {
        s.user_input = true;
    }
    b.apply(wire::decode(&wire::encode(&event).unwrap()).unwrap());
    let a = b
        .agents()
        .find(|a| a.process().is_some_and(|p| p.pid == 42))
        .unwrap();
    assert_eq!(a.spans.status_underlying(), Status::Permission);
    assert!(
        a.spans
            .attention
            .iter()
            .any(|s| s.end.is_none() && s.user_input)
    );
}

#[cfg(feature = "history")]
#[test]
fn restart_replays_unowned_hooks_and_durable_recovery_without_rewriting_raw_events() {
    let mut conn = rusqlite::Connection::open_in_memory().unwrap();
    conn.execute_batch("CREATE TABLE events(seq INTEGER PRIMARY KEY AUTOINCREMENT,at INTEGER,kind INTEGER,key BLOB,bytes BLOB); CREATE TABLE live(key BLOB PRIMARY KEY,since INTEGER); CREATE TABLE takeovers(victim BLOB,taker BLOB,since INTEGER,PRIMARY KEY(victim,taker));").unwrap();
    let mut b = Switchboard::new();
    let mut entries = Vec::new();
    for event in [
        detect(42),
        hook(None, "a", Action::RunStart, 12),
        hook(None, "a", Action::RunEnd, 18),
        recovered(42, "a", None, 10, 20, 2),
    ] {
        journal::apply(&mut b, event, &mut entries);
    }
    journal::write(&mut conn, &entries).unwrap();
    let restored = journal::replay(journal::read_live(&conn).unwrap());
    assert_eq!(state(&restored, 42), (Some("a"), 2));
    let a = restored.agents().next().unwrap();
    assert_eq!(
        (a.spans.activity[0].start, a.spans.activity[0].end),
        (12, Some(18))
    );
    let unowned: i64 = conn
        .query_row(
            "SELECT count(*) FROM events WHERE key IS NULL AND kind=3",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unowned, 2);
    let mut restarted = journal::replay(journal::read_live(&conn).unwrap());
    assert!(restarted.take_settled().is_empty());
}

#[test]
fn rejects_listener_aliases_and_only_accepts_loopback_connected_endpoints() {
    assert!(
        recovery::unique(&[("a".into(), key(42).into()), ("b".into(), key(42).into())]).is_empty()
    );
    assert_eq!(
        recovery::unique(&[("a".into(), key(42).into()), ("b".into(), key(43).into())]).len(),
        2
    );
    for origin in [
        "http://example.com:42",
        "http://0.0.0.0:42",
        "http://127.0.0.1:0",
        "http://u:p@127.0.0.1:42",
        "http://127.0.0.1:42/path",
    ] {
        assert!(
            recovery::endpoint(
                &json!({"name":"codex_tui","runtimeStatus":"connected","httpOrigin":origin})
            )
            .is_none()
        );
    }
    assert_eq!(
        recovery::endpoint(
            &json!({"name":"codex_tui","runtimeStatus":"connected","httpOrigin":"http://[::1]:42"})
        )
        .unwrap()
        .port(),
        42
    );
    for status in [
        json!({"type":"notLoaded"}),
        json!({"type":"systemError"}),
        json!({"type":"active","activeFlags":["newUnknownFlag"]}),
    ] {
        assert_eq!(recovery::status(&json!({"status":status})), None);
    }
}

struct Listener(std::process::Child);

impl Drop for Listener {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        self.0.wait().unwrap();
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Normal,
    Ambiguous,
    Switch,
    Reconnect,
    Observer,
}

// Socket owners are resolved through /proc/net/tcp and /proc/PID/fd, so Linux only.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn websocket_transport_resolves_real_socket_owners_and_handles_switches_and_reconnects() {
    use futures_util::{SinkExt, StreamExt};
    use std::{
        io::BufRead,
        process::{Command, Stdio},
        sync::Arc,
        time::Duration,
    };
    use tokio::sync::{mpsc, watch};
    use tokio_tungstenite::tungstenite::Message;

    let mut env = common::env::lock();
    let mut listener = Listener(
        Command::new("python3")
            .arg("tests/fixtures/codex/listener.py")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    std::io::BufReader::new(listener.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let info: serde_json::Value = serde_json::from_str(&line).unwrap();
    let pid = info["pid"].as_i64().unwrap() as i32;
    let port = info["port"].as_u64().unwrap() as u16;
    let key = switchboard::process::key_for_pid(pid).unwrap();
    let process = switchboard::process::snapshot(key, &[]).unwrap();
    assert_eq!(process.harness, Harness::Codex);
    for (case, mode) in [
        Mode::Normal,
        Mode::Ambiguous,
        Mode::Switch,
        Mode::Reconnect,
        Mode::Observer,
    ]
    .into_iter()
    .enumerate()
    {
        let dir = common::scratch(format!("switchboard-rws-{}-{case}", std::process::id()));
        std::fs::create_dir_all(dir.join("app-server-control")).unwrap();
        let socket =
            tokio::net::UnixListener::bind(dir.join("app-server-control/app-server-control.sock"))
                .unwrap();
        // SAFETY: nothing in this binary reads the environment outside std, and `env` keeps
        // other tests from changing it. The previous case's tasks were aborted and awaited, and
        // their spawn_blocking work reads only /proc.
        unsafe {
            env.set("CODEX_HOME", &dir);
            env.remove("SWITCHBOARD_CODEX");
        }
        let (done, mut completed) = mpsc::channel(8);
        let server = tokio::spawn(async move {
            let mut connections = 0;
            loop {
                let (stream, _) = socket.accept().await.unwrap();
                connections += 1;
                let done = done.clone();
                tokio::spawn(async move {
                    let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
                    if mode == Mode::Reconnect && connections == 1 {
                        return;
                    }
                    let mut lists = 0;
                    while let Some(Ok(message)) = ws.next().await {
                        let Message::Text(text) = message else {
                            continue;
                        };
                        let msg: serde_json::Value = serde_json::from_str(&text).unwrap();
                        let method = msg["method"].as_str().unwrap();
                        if method == "initialized" {
                            continue;
                        }
                        assert!(switchboard::codex::allowed_request(method));
                        let result = match method {
                            "initialize" => json!({}),
                            "thread/loaded/list" => {
                                lists += 1;
                                let ids = if mode == Mode::Ambiguous {
                                    vec!["root", "older"]
                                } else if mode == Mode::Switch && lists > 1 {
                                    vec!["next"]
                                } else {
                                    vec!["root"]
                                };
                                if lists >= 2 {
                                    let _ = done.try_send(());
                                }
                                json!({"data":ids,"nextCursor":null})
                            }
                            "mcpServerStatus/list" => {
                                json!({"data":[{"name":"codex_tui","runtimeStatus":"connected","httpOrigin":format!("http://127.0.0.1:{port}")}],"nextCursor":null})
                            }
                            "thread/read" => {
                                json!({"thread":{"id":msg["params"]["threadId"],"status":{"type":"idle"}}})
                            }
                            "thread/turns/list" => {
                                json!({"data":[{"id":"turn","status":"completed","completedAt":chrono::Utc::now().timestamp()}]})
                            }
                            _ => panic!("unexpected method {method}"),
                        };
                        if ws
                            .send(Message::Text(
                                json!({"id":msg["id"],"result":result}).to_string().into(),
                            ))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                });
            }
        });
        let target = Target {
            key: key.into(),
            location: Some(switchboard::model::location::Location::Tty(process.tty)),
            title: String::new(),
            project: String::new(),
            session: (mode == Mode::Observer).then(|| "root".into()),
            observed_at: chrono::Utc::now().timestamp_millis() - 10000,
            status: Status::Unknown,
            suspended: false,
            status_since: 0,
            harness: Harness::Codex,
            cwd: Some("/tmp/shared-project".into()),
            children: 0,
            children_seen: 0,
            place: None,
            provider: None,
            model: None,
            subagents: Vec::new(),
            waiting_on: Vec::new(),
            services: Vec::new(),
            parent: None,
        };
        assert_eq!(
            recovery::owner(
                format!("127.0.0.1:{port}").parse().unwrap(),
                std::slice::from_ref(&target)
            )
            .unwrap(),
            Some(key.into())
        );
        let mut reused = target.clone();
        let held = reused.key.process().unwrap();
        reused.key =
            switchboard::model::agents::AgentKey::Process(switchboard::process::ProcessKey {
                starttime: held.starttime + 1,
                ..held
            });
        assert!(
            recovery::owner(format!("127.0.0.1:{port}").parse().unwrap(), &[reused])
                .unwrap()
                .is_none()
        );
        let (_views, view) = watch::channel(Arc::new(LiveView {
            targets: vec![target],
            ..Default::default()
        }));
        let (tx, mut rx) = mpsc::channel(8);
        let task = if mode == Mode::Observer {
            tokio::spawn(switchboard::codex::run(view, tx))
        } else {
            tokio::spawn(recovery::run(view, tx))
        };
        if mode == Mode::Ambiguous {
            tokio::time::timeout(Duration::from_secs(5), completed.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(
                tokio::time::timeout(Duration::from_millis(100), rx.recv())
                    .await
                    .is_err()
            );
        } else {
            let event = tokio::time::timeout(Duration::from_secs(12), rx.recv())
                .await
                .unwrap()
                .unwrap();
            if mode == Mode::Observer {
                let EventKind::Hook(h) = event.kind else {
                    panic!()
                };
                assert_eq!((h.key, h.action), (Some(key.into()), Action::RunEnd));
            } else {
                let EventKind::SessionSnapshot(s) = event.kind else {
                    panic!()
                };
                assert_eq!(s.key, key.into());
                assert_eq!(
                    s.session,
                    if mode == Mode::Switch { "next" } else { "root" }
                );
                assert_eq!(s.status, Status::Idle);
            }
        }
        task.abort();
        let _ = task.await;
        server.abort();
        let _ = server.await;
        std::fs::remove_dir_all(dir).unwrap();
    }
}
