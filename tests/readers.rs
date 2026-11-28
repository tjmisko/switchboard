#![cfg(feature = "attention")]
// The daemon tests need Linux-only helpers.
#![cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]
mod common;

use serde_json::{Value, json};
use std::{
    collections::HashSet,
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use switchboard::{
    Event,
    config::Reader,
    model::events::EventKind,
    provider::{self, Datagram},
    readers::{self, Change, Found, Message, Readers, Report, Row, Session, Snapshot},
    sys::{ProcState, Stat},
};
use tokio::sync::{mpsc, watch};

const NOW: i64 = 1_800_000_000_000;
const BEAT: i64 = readers::HEARTBEAT_MS;

fn session(agent: &str, id: &str) -> Session {
    Session {
        agent: agent.into(),
        id: id.into(),
    }
}

fn bytes(value: Value) -> Vec<u8> {
    value.to_string().into_bytes()
}

fn show(session_id: Value) -> Value {
    let agent = if session_id.is_null() {
        Value::Null
    } else {
        json!("claude")
    };
    json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "show", "agent": agent, "session": session_id})
}

fn reader_message(value: Value) -> Result<(Message, Option<i32>), &'static str> {
    match provider::dispatch(&bytes(value), NOW)? {
        Datagram::Reader(message, claimed) => Ok((message, claimed)),
        _ => Err("not a reader message"),
    }
}

#[test]
fn should_attach_when_a_reader_sends_show_with_a_session() {
    let mut readers = Readers::default();
    let out = readers.show(10, 7, "limpid", Some(session("claude", "abc")), NOW);
    assert_eq!(
        out,
        [Change::Attach {
            pid: 10,
            starttime: 7,
            agent: Some("claude".into()),
            session: Some("abc".into()),
        }]
    );
}

#[test]
fn should_detach_when_a_reader_sends_show_with_no_session() {
    let mut readers = Readers::default();
    readers.show(10, 7, "limpid", Some(session("claude", "abc")), NOW);
    let out = readers.show(10, 7, "limpid", None, NOW + 1);
    assert_eq!(out, [Change::Detach { pid: 10 }]);
}

#[test]
fn should_emit_nothing_when_a_reader_with_no_session_shows_again() {
    let mut readers = Readers::default();
    assert!(readers.show(10, 7, "limpid", None, NOW).is_empty());
    assert!(readers.show(10, 7, "limpid", None, NOW + BEAT).is_empty());
}

#[test]
fn should_detach_when_a_reader_sends_close() {
    let mut readers = Readers::default();
    readers.show(10, 7, "limpid", Some(session("claude", "abc")), NOW);
    assert_eq!(readers.close(10), [Change::Detach { pid: 10 }]);
    assert!(readers.close(10).is_empty());
}

#[test]
fn should_not_repeat_the_attach_when_a_heartbeat_names_the_same_session() {
    let mut readers = Readers::default();
    readers.show(10, 7, "limpid", Some(session("claude", "abc")), NOW);
    assert!(
        readers
            .show(10, 7, "limpid", Some(session("claude", "abc")), NOW + BEAT)
            .is_empty()
    );
}

#[test]
fn should_attach_again_when_a_reader_shows_another_session() {
    let mut readers = Readers::default();
    readers.show(10, 7, "limpid", Some(session("claude", "abc")), NOW);
    let out = readers.show(10, 7, "limpid", Some(session("codex", "def")), NOW + 5);
    assert_eq!(
        out,
        [Change::Attach {
            pid: 10,
            starttime: 7,
            agent: Some("codex".into()),
            session: Some("def".into())
        }]
    );
}

#[test]
fn should_detach_then_attach_when_a_pid_is_reused_by_a_new_process() {
    let mut readers = Readers::default();
    readers.show(10, 7, "limpid", Some(session("claude", "abc")), NOW);
    let out = readers.show(10, 8, "limpid", Some(session("claude", "abc")), NOW + 5);
    assert_eq!(out.len(), 2);
    assert_eq!(out[0], Change::Detach { pid: 10 });
    assert!(matches!(out[1], Change::Attach { starttime: 8, .. }));
}

#[test]
fn should_drop_a_reader_after_three_missed_heartbeats() {
    let mut readers = Readers::default();
    readers.show(10, 7, "limpid", Some(session("claude", "abc")), NOW);
    assert!(readers.expire(NOW + 3 * BEAT).is_empty());
    assert_eq!(
        readers.expire(NOW + 3 * BEAT + 1),
        [Change::Detach { pid: 10 }]
    );
    assert!(readers.expire(NOW + 10 * BEAT).is_empty());
}

#[test]
fn should_keep_a_reader_when_heartbeats_keep_arriving() {
    let mut readers = Readers::default();
    readers.show(10, 7, "limpid", Some(session("claude", "abc")), NOW);
    readers.show(
        10,
        7,
        "limpid",
        Some(session("claude", "abc")),
        NOW + 2 * BEAT,
    );
    assert!(readers.expire(NOW + 4 * BEAT).is_empty());
}

#[test]
fn should_ignore_a_death_when_the_starttime_belongs_to_another_process() {
    let mut readers = Readers::default();
    readers.show(10, 7, "limpid", Some(session("claude", "abc")), NOW);
    assert!(readers.died(10, 99).is_empty());
    assert_eq!(readers.died(10, 7), [Change::Detach { pid: 10 }]);
}

#[test]
fn should_keep_parsing_provider_datagrams_when_they_have_no_kind() {
    let plain = json!({"v": 1, "source": "aider", "session_id": "one", "event": "RunStart"});
    assert!(matches!(
        provider::dispatch(&bytes(plain.clone()), NOW),
        Ok(Datagram::Provider(_))
    ));
    let mut tagged = plain;
    tagged["kind"] = json!("provider");
    assert!(matches!(
        provider::dispatch(&bytes(tagged), NOW),
        Ok(Datagram::Provider(_))
    ));
}

#[test]
fn should_parse_a_show_with_a_session_when_the_agent_is_a_built_in_harness() {
    let (message, claimed) = reader_message(show(json!("b2a07c4c"))).unwrap();
    assert_eq!(claimed, None);
    assert_eq!(
        message,
        Message::Show {
            name: "limpid".into(),
            session: Some(session("claude", "b2a07c4c"))
        }
    );
}

#[test]
fn should_prefix_the_session_with_the_source_when_the_agent_is_a_provider() {
    let mut value = show(json!("one"));
    value["agent"] = json!("aider");
    let (message, _) = reader_message(value).unwrap();
    assert_eq!(
        message,
        Message::Show {
            name: "limpid".into(),
            session: Some(session("aider", "aider:one"))
        }
    );
}

#[test]
fn should_parse_a_show_with_no_session_when_agent_and_session_are_null() {
    let (message, _) = reader_message(show(Value::Null)).unwrap();
    assert_eq!(
        message,
        Message::Show {
            name: "limpid".into(),
            session: None
        }
    );
}

#[test]
fn should_parse_a_close() {
    let value = json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "close"});
    let (message, _) = reader_message(value).unwrap();
    assert_eq!(message, Message::Close);
}

#[test]
fn should_reject_an_oversized_or_malformed_reader_message() {
    let mut oversized = show(json!("abc"));
    oversized["pad"] = json!("x".repeat(provider::PROVIDER_MAX));
    assert!(provider::dispatch(&bytes(oversized), NOW).is_err());
    let cases = [
        json!({"v": 1, "kind": "reader", "event": "show"}),
        json!({"v": 1, "kind": "reader", "reader": "", "event": "show"}),
        json!({"v": 1, "kind": "reader", "reader": "Lim Pid", "event": "close"}),
        json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "open"}),
        json!({"v": 1, "kind": "reader", "reader": "limpid"}),
        json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "show", "agent": "claude", "session": null}),
        json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "show", "agent": null, "session": "abc"}),
        json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "show", "agent": "Claude Code", "session": "abc"}),
        json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "show", "agent": "claude", "session": "a\nb"}),
        json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "show", "agent": "claude", "session": ""}),
        json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "show", "agent": "claude", "session": 5}),
        json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "close", "pid": "x"}),
        json!({"v": 2, "kind": "reader", "reader": "limpid", "event": "close"}),
        json!({"v": 1, "kind": 5, "reader": "limpid", "event": "close"}),
        json!({"v": 1, "kind": "other", "reader": "limpid", "event": "close"}),
        json!([1, 2]),
    ];
    for case in cases {
        assert!(
            provider::dispatch(&bytes(case.clone()), NOW).is_err(),
            "{case}"
        );
    }
    let long = json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "show", "agent": "claude", "session": "s".repeat(300)});
    assert!(provider::dispatch(&bytes(long), NOW).is_err());
    assert!(provider::dispatch(b"\xff\xfe", NOW).is_err());
}

#[cfg(target_os = "linux")]
#[test]
fn should_take_the_pid_from_the_kernel_credentials_and_ignore_a_payload_pid_on_linux() {
    assert_eq!(readers::resolve_pid(Some(42), Some(1)), Some(42));
    assert_eq!(readers::resolve_pid(Some(42), None), Some(42));
    assert_eq!(readers::resolve_pid(None, Some(1)), None);
}

#[cfg(target_os = "macos")]
#[test]
fn should_take_the_payload_pid_on_macos() {
    assert_eq!(readers::resolve_pid(None, Some(5)), Some(5));
}

fn stat(pid: i32, comm: &str) -> Stat {
    Stat {
        pid,
        ppid: 1,
        tty: 0,
        starttime: 100 + pid as u64,
        state: ProcState::Sleeping,
        comm: comm.into(),
    }
}

fn configured() -> Vec<Reader> {
    vec![Reader {
        name: "limpid".into(),
        comm: "limpid".into(),
        class: "limpid".into(),
    }]
}

#[test]
fn should_list_a_running_reader_that_never_sent_a_message_as_unattached() {
    let stats = [stat(1, "bash"), stat(2, "limpid"), stat(3, "limpid-helper")];
    let found = readers::discover(&stats, &configured(), |_| true, |_| Some(NOW - 5));
    assert_eq!(
        found,
        [Found {
            pid: 2,
            starttime: 102,
            name: "limpid".into(),
            since: NOW - 5
        }]
    );
    let snapshot = Snapshot::build(&Readers::default(), &found, None);
    assert_eq!(snapshot.rows.len(), 1);
    assert_eq!(snapshot.rows[0].session, None);
    assert_eq!(snapshot.rows[0].pid, 2);
}

#[test]
fn should_not_list_a_reader_when_another_user_owns_the_process() {
    let stats = [stat(2, "limpid")];
    assert!(readers::discover(&stats, &configured(), |_| false, |_| None).is_empty());
}

#[test]
fn should_match_a_comm_cut_to_fifteen_characters_when_the_configured_comm_is_longer() {
    let long = vec![Reader {
        name: "viewer".into(),
        comm: "a-very-long-viewer".into(),
        class: "x".into(),
    }];
    let stats = [stat(2, "a-very-long-vie")];
    assert_eq!(
        readers::discover(&stats, &long, |_| true, |_| None).len(),
        1
    );
}

#[test]
fn should_list_a_discovered_reader_once_when_it_also_sent_a_message() {
    let mut known = Readers::default();
    known.show(2, 102, "limpid", Some(session("claude", "abc")), NOW);
    let found = readers::discover(&[stat(2, "limpid")], &configured(), |_| true, |_| None);
    let snapshot = Snapshot::build(&known, &found, None);
    assert_eq!(snapshot.rows.len(), 1);
    assert_eq!(snapshot.rows[0].session.as_deref(), Some("abc"));
}

#[test]
fn should_mark_the_focused_reader_when_its_pid_is_the_active_window() {
    let mut known = Readers::default();
    known.show(2, 102, "limpid", None, NOW);
    known.show(3, 103, "limpid", None, NOW);
    let snapshot = Snapshot::build(&known, &[], Some(3));
    let focused: Vec<_> = snapshot.rows.iter().map(|r| (r.pid, r.focused)).collect();
    assert_eq!(focused, [(2, false), (3, true)]);
}

fn row(pid: i32, session: Option<&str>) -> Row {
    Row {
        pid,
        name: "limpid".into(),
        session: session.map(String::from),
        since: NOW,
        focused: pid == 5,
    }
}

#[test]
fn should_put_readers_under_their_target_and_the_rest_in_unattached_readers() {
    use switchboard::{
        Harness,
        model::{live::Target, status::Status},
    };
    let target = |pid: i32, session: &str| Target {
        key: switchboard::process::ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        }
        .into(),
        location: None,
        title: String::new(),
        project: String::new(),
        session: Some(session.into()),
        observed_at: 0,
        status: Status::Idle,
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
    };
    let targets = [target(1, "a"), target(2, "b")];
    let mut json = json!({"v": 2, "targets": [{"session": "a"}, {"session": "b"}]});
    let snapshot = Snapshot {
        rows: vec![
            row(4, Some("a")),
            row(5, Some("a")),
            row(6, None),
            row(7, Some("gone")),
        ],
    };
    readers::annotate(&mut json, &targets, &snapshot);
    assert_eq!(json["v"], 2);
    let first = json["targets"][0]["readers"].as_array().unwrap();
    assert_eq!(
        first
            .iter()
            .map(|r| r["pid"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [4, 5]
    );
    assert_eq!(first[1]["focused"], true);
    assert_eq!(first[0]["focused"], false);
    assert_eq!(first[0]["name"], "limpid");
    assert_eq!(first[0]["since"], NOW);
    assert_eq!(json["targets"][1]["readers"], json!([]));
    let loose = json["unattached_readers"].as_array().unwrap();
    assert_eq!(
        loose
            .iter()
            .map(|r| r["pid"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [6, 7]
    );
}

#[test]
fn should_ask_hyprland_to_focus_the_window_by_pid_when_focusing_a_reader() {
    let requests = readers::focus_requests(4242);
    assert!(requests[0].contains("pid:4242"), "{requests:?}");
    assert_eq!(requests[1], "dispatch focuswindow pid:4242");
}

#[test]
fn should_refuse_a_pid_that_is_not_positive_when_focusing_a_reader() {
    assert!(readers::parse_pid("0").is_err());
    assert!(readers::parse_pid("-3").is_err());
    assert!(readers::parse_pid("1; rm").is_err());
    assert_eq!(readers::parse_pid("17").unwrap(), 17);
}

async fn next_kind(events: &mut mpsc::Receiver<Event>) -> EventKind {
    tokio::time::timeout(Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap()
        .kind
}

fn start_task() -> (
    mpsc::Sender<Report>,
    mpsc::Receiver<Event>,
    watch::Receiver<Arc<Snapshot>>,
) {
    let (reports_tx, reports) = mpsc::channel(16);
    let (events, events_rx) = mpsc::channel(16);
    let (snapshot_tx, snapshot) = watch::channel(Arc::new(Snapshot::default()));
    tokio::spawn(readers::run(reports, events, snapshot_tx, Vec::new()));
    (reports_tx, events_rx, snapshot)
}

#[tokio::test]
async fn should_send_an_attach_event_when_a_report_names_a_live_process() {
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let (reports, mut events, snapshot) = start_task();
    let pid = child.id() as i32;
    let message = Message::Show {
        name: "limpid".into(),
        session: Some(session("claude", "abc")),
    };
    reports
        .send(Report {
            pid,
            at: NOW,
            message,
        })
        .await
        .unwrap();
    let kind = next_kind(&mut events).await;
    assert!(
        matches!(&kind, EventKind::ReaderAttach { pid: p, session: Some(s), .. } if *p == pid && s == "abc"),
        "{kind:?}"
    );
    let mut snapshot = snapshot;
    tokio::time::timeout(
        Duration::from_secs(5),
        snapshot.wait_for(|s| s.rows.iter().any(|r| r.pid == pid)),
    )
    .await
    .unwrap()
    .unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
}

#[tokio::test]
async fn should_detach_when_the_reader_process_dies() {
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let (reports, mut events, mut snapshot) = start_task();
    let pid = child.id() as i32;
    let message = Message::Show {
        name: "limpid".into(),
        session: Some(session("claude", "abc")),
    };
    reports
        .send(Report {
            pid,
            at: NOW,
            message,
        })
        .await
        .unwrap();
    assert!(matches!(
        next_kind(&mut events).await,
        EventKind::ReaderAttach { .. }
    ));
    child.kill().unwrap();
    child.wait().unwrap();
    let kind = next_kind(&mut events).await;
    assert!(
        matches!(kind, EventKind::ReaderDetach { pid: p } if p == pid),
        "{kind:?}"
    );
    tokio::time::timeout(
        Duration::from_secs(5),
        snapshot.wait_for(|s| s.rows.iter().all(|r| r.pid != pid)),
    )
    .await
    .unwrap()
    .unwrap();
}

#[tokio::test]
async fn should_ignore_a_report_when_the_pid_is_not_a_live_process() {
    let (reports, mut events, _) = start_task();
    let message = Message::Show {
        name: "limpid".into(),
        session: Some(session("claude", "abc")),
    };
    reports
        .send(Report {
            pid: i32::MAX,
            at: NOW,
            message,
        })
        .await
        .unwrap();
    let after = Message::Show {
        name: "limpid".into(),
        session: Some(session("claude", "abc")),
    };
    let own = std::process::id() as i32;
    reports
        .send(Report {
            pid: own,
            at: NOW,
            message: after,
        })
        .await
        .unwrap();
    let kind = next_kind(&mut events).await;
    assert!(
        matches!(&kind, EventKind::ReaderAttach { pid, .. } if *pid == own),
        "{kind:?}"
    );
}

#[tokio::test]
async fn should_detach_when_a_close_report_arrives() {
    let (reports, mut events, _) = start_task();
    let own = std::process::id() as i32;
    let message = Message::Show {
        name: "limpid".into(),
        session: Some(session("claude", "abc")),
    };
    reports
        .send(Report {
            pid: own,
            at: NOW,
            message,
        })
        .await
        .unwrap();
    assert!(matches!(
        next_kind(&mut events).await,
        EventKind::ReaderAttach { .. }
    ));
    reports
        .send(Report {
            pid: own,
            at: NOW + 1,
            message: Message::Close,
        })
        .await
        .unwrap();
    let kind = next_kind(&mut events).await;
    assert!(
        matches!(kind, EventKind::ReaderDetach { pid } if pid == own),
        "{kind:?}"
    );
}

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-readers-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

struct Daemon {
    child: std::process::Child,
    root: PathBuf,
}

impl Daemon {
    fn start(name: &str, config: Option<&str>) -> Self {
        let root = temp(name);
        for dir in ["run", "state", "projects", "sessions"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        if let Some(text) = config {
            std::fs::write(root.join("config"), text).unwrap();
        }
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(Self::env(&root))
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(root.join("stderr")).unwrap())
            .spawn()
            .unwrap();
        let daemon = Self { child, root };
        daemon.wait_for(|| daemon.socket().exists() && daemon.live().is_some());
        daemon
    }

    fn env(root: &Path) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("SWITCHBOARD_RUNTIME_DIR", root.join("run")),
            ("XDG_RUNTIME_DIR", root.join("run")),
            ("SWITCHBOARD_STATE_DIR", root.join("state")),
            ("SWITCHBOARD_LISTEN", "off".into()),
            ("SWITCHBOARD_CONFIG", root.join("config")),
            ("SWITCHBOARD_CLAUDE_PROJECTS", root.join("projects")),
            ("SWITCHBOARD_CLAUDE_SESSIONS", root.join("sessions")),
            ("SWITCHBOARD_CODEX_INDEX", root.join("codex.jsonl")),
            ("SWITCHBOARD_CODEX", "/bin/false".into()),
            ("SWITCHBOARD_HOSTS", root.join("hosts")),
            ("SWITCHBOARD_PROVIDERS", root.join("providers")),
            ("HOME", root.into()),
            ("XDG_CONFIG_HOME", root.into()),
        ]
    }

    fn socket(&self) -> PathBuf {
        self.root.join("run/providers.sock")
    }

    fn wait_for(&self, mut ready: impl FnMut() -> bool) {
        let started = Instant::now();
        while !ready() {
            assert!(
                started.elapsed() < Duration::from_secs(8),
                "not ready in time\n{}",
                self.stderr()
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn live(&self) -> Option<Value> {
        serde_json::from_slice(&std::fs::read(self.root.join("run/live.json")).ok()?).ok()
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(self.root.join("stderr")).unwrap_or_default()
    }

    fn send_json(&self, value: Value) {
        let socket = UnixDatagram::unbound().unwrap();
        socket
            .send_to(value.to_string().as_bytes(), self.socket())
            .unwrap();
    }

    fn unattached(&self) -> Vec<Value> {
        self.live()
            .and_then(|live| live["unattached_readers"].as_array().cloned())
            .unwrap_or_default()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let pid = rustix::process::Pid::from_child(&self.child);
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::INT);
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn should_list_the_sender_pid_from_the_kernel_when_the_payload_claims_another_pid() {
    let daemon = Daemon::start("credentials", None);
    let mut message = show(json!("nosuch"));
    message["pid"] = json!(1);
    daemon.send_json(message);
    let own = std::process::id() as i64;
    daemon.wait_for(|| daemon.unattached().iter().any(|r| r["pid"] == own));
    assert!(daemon.unattached().iter().all(|r| r["pid"] != 1));
}

#[cfg(target_os = "linux")]
fn aider_row(live: &Value) -> Value {
    live["targets"]
        .as_array()
        .and_then(|rows| rows.iter().find(|row| row["session"] == "aider:one"))
        .cloned()
        .unwrap_or(Value::Null)
}

#[test]
fn should_list_readers_under_their_agent_row_when_a_show_names_its_session() {
    let daemon = Daemon::start("under", None);
    daemon.send_json(json!({"v": 1, "source": "aider", "session_id": "one", "event": "RunStart", "cwd": "/tmp/project"}));
    daemon.wait_for(|| {
        daemon
            .live()
            .is_some_and(|l| !aider_row(&l).is_null())
    });
    let mut message = show(json!("one"));
    message["agent"] = json!("aider");
    daemon.send_json(message);
    let own = std::process::id() as i64;
    daemon.wait_for(|| {
        daemon.live().is_some_and(|l| {
            aider_row(&l)["readers"]
                .as_array()
                .is_some_and(|r| r.iter().any(|r| r["pid"] == own))
        })
    });
    assert!(daemon.unattached().is_empty());
    let mut close = json!({"v": 1, "kind": "reader", "reader": "limpid", "event": "close"});
    close["pid"] = json!(own);
    daemon.send_json(close);
    daemon.wait_for(|| {
        daemon
            .live()
            .is_some_and(|l| aider_row(&l)["readers"] == json!([]))
    });
    assert_eq!(daemon.live().unwrap()["v"], 2);
}

#[cfg(target_os = "linux")]
#[test]
fn should_list_a_reader_that_never_sent_a_message_when_its_comm_is_configured() {
    let tool = common::Tool::sleep();
    let config = format!("reader pbview {} pbview\n", tool.comm);
    let daemon = Daemon::start("silent", Some(&config));
    let pty = common::Pty::spawn(&tool, &["300"], &[]);
    daemon.wait_for(|| {
        daemon
            .unattached()
            .iter()
            .any(|r| r["pid"] == pty.pid && r["name"] == "pbview")
    });
    let seen: HashSet<_> = daemon
        .unattached()
        .iter()
        .map(|r| r["focused"].clone())
        .collect();
    assert!(seen.iter().all(Value::is_boolean));
}
