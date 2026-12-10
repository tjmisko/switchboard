#![cfg(unix)]
// Helpers for the Linux-only renamed-process tests are unused elsewhere.
#![cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]
use switchboard::{Event, model::events::EventKind, wire};
mod common;
use common::{Pty, Tool, within};
use serde_json::{Value, json};
use std::{
    os::unix::fs::PermissionsExt,
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-report-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn env(root: &Path) -> Vec<(&'static str, PathBuf)> {
    vec![
        ("SWITCHBOARD_RUNTIME_DIR", root.join("run")),
        ("XDG_RUNTIME_DIR", root.join("run")),
        ("SWITCHBOARD_STATE_DIR", root.join("state")),
        ("SWITCHBOARD_LISTEN", "off".into()),
        ("SWITCHBOARD_CLAUDE_PROJECTS", root.join("projects")),
        ("SWITCHBOARD_CLAUDE_SESSIONS", root.join("sessions")),
        ("SWITCHBOARD_CODEX_INDEX", root.join("codex.jsonl")),
        ("SWITCHBOARD_CODEX", "/bin/false".into()),
        ("SWITCHBOARD_HOSTS", root.join("hosts")),
        ("SWITCHBOARD_HARNESSES", root.join("harnesses")),
        ("HOME", root.into()),
        ("XDG_CONFIG_HOME", root.into()),
    ]
}

struct Daemon {
    child: std::process::Child,
    root: PathBuf,
}

impl Daemon {
    fn start(name: &str) -> Self {
        Self::start_with(name, None)
    }

    fn start_with(name: &str, harnesses: Option<&str>) -> Self {
        let root = temp(name);
        for dir in ["run", "state", "projects", "sessions"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        if let Some(text) = harnesses {
            std::fs::write(root.join("harnesses"), text).unwrap();
        }
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(env(&root))
            .stdout(std::process::Stdio::null())
            .stderr(std::fs::File::create(root.join("stderr")).unwrap())
            .spawn()
            .unwrap();
        let daemon = Self { child, root };
        daemon.wait_for(|| daemon.socket().exists() && daemon.command("metrics").is_some());
        daemon
    }

    fn socket(&self) -> PathBuf {
        self.root.join("run/events.sock")
    }

    fn wait_for(&self, mut ready: impl FnMut() -> bool) {
        let started = Instant::now();
        while !ready() {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "not ready in time"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn command(&self, word: &str) -> Option<Value> {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
            .arg(word)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(env(&self.root))
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        serde_json::from_slice(&output.stdout).ok()
    }

    fn targets(&self) -> Vec<Value> {
        self.command("list")
            .and_then(|list| list["targets"].as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter(|t| t["navigable"] == false)
            .collect()
    }

    fn row(&self, pid: i32) -> Option<Value> {
        self.command("list")?["targets"]
            .as_array()?
            .iter()
            .find(|t| t["pid"] == pid)
            .cloned()
    }

    fn reported_row(&self, agent: &str) -> Option<Value> {
        self.command("list")?["targets"]
            .as_array()?
            .iter()
            .find(|t| t["pid"].is_null() && t["agent"] == agent)
            .cloned()
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(self.root.join("stderr")).unwrap_or_default()
    }

    fn metric(&self, name: &str) -> u64 {
        self.command("metrics").unwrap()[name].as_u64().unwrap()
    }

    fn send(&self, bytes: &[u8]) {
        let socket = UnixDatagram::unbound().unwrap();
        // macOS caps a datagram at the send buffer (2 KiB by default).
        rustix::net::sockopt::set_socket_send_buffer_size(&socket, bytes.len() + 1024).unwrap();
        socket.send_to(bytes, self.socket()).unwrap();
    }

    fn send_json(&self, value: Value) {
        self.send(value.to_string().as_bytes());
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

fn run_start(id: &str) -> Value {
    json!({"v": 1, "source": "aider", "session_id": id, "event": "RunStart", "cwd": "/tmp/project"})
}

#[test]
fn should_create_events_sock_with_mode_0600_when_the_daemon_starts() {
    let daemon = Daemon::start("mode");
    let mode = std::fs::metadata(daemon.socket())
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(
        daemon
            .root
            .join("run")
            .starts_with(common::scratch_parent())
    );
}

#[test]
fn should_list_what_live_json_holds_when_the_feed_has_been_written() {
    let daemon = Daemon::start("list-feed");
    let mut list = None;
    within(Duration::from_secs(3), || {
        let file = std::fs::read(daemon.root.join("run/live.json")).ok();
        list = daemon.command("list");
        list.is_some() && list == file.and_then(|bytes| serde_json::from_slice(&bytes).ok())
    });
    assert!(list.unwrap()["publisher_pid"].is_u64());
}

#[test]
fn should_list_a_reported_row_as_not_navigable_when_a_run_start_arrives() {
    let daemon = Daemon::start("row");
    daemon.send_json(run_start("one"));
    daemon.wait_for(|| !daemon.targets().is_empty());
    let targets = daemon.targets();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["agent"], "aider");
    assert_eq!(targets[0]["navigable"], false);
    assert_eq!(targets[0]["session"], "aider:one");
    assert_eq!(targets[0]["status_name"], "working");
}

#[test]
fn should_remove_the_row_when_a_session_end_arrives() {
    let daemon = Daemon::start("end");
    daemon.send_json(run_start("one"));
    daemon.wait_for(|| !daemon.targets().is_empty());
    let mut end = run_start("one");
    end["event"] = json!("SessionEnd");
    daemon.send_json(end);
    daemon.wait_for(|| daemon.targets().is_empty());
}

#[test]
fn should_count_rejections_when_garbage_oversized_and_v2_datagrams_arrive() {
    let daemon = Daemon::start("reject");
    daemon.send(b"garbage");
    daemon.send(&vec![b'x'; 3000]);
    let mut v2 = run_start("one");
    v2["v"] = json!(2);
    daemon.send_json(v2);
    daemon.wait_for(|| daemon.metric("report_received") == 3);
    assert_eq!(daemon.metric("report_rejected"), 3);
    assert!(daemon.targets().is_empty());
    daemon.send_json(run_start("still-up"));
    daemon.wait_for(|| daemon.targets().len() == 1);
    assert_eq!(daemon.metric("report_rejected"), 3);
}

#[test]
fn should_never_publish_a_process_event_when_a_datagram_is_crafted_as_a_wire_process_detect() {
    let daemon = Daemon::start("wire");
    let own = switchboard::process::key_for_pid(std::process::id() as i32).unwrap();
    let detect = Event {
        at: chrono::Utc::now().timestamp_millis(),
        kind: EventKind::ProcessDetect(switchboard::Process {
            pid: own.pid,
            ppid: 1,
            tty: 5,
            harness: switchboard::Harness::Claude,
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            starttime: own.starttime,
            boot: own.boot,
            parent: None,
        }),
    };
    let bytes = wire::encode(&detect).unwrap();
    daemon.send(&bytes);
    daemon.wait_for(|| daemon.metric("report_rejected") == 1);
    UnixDatagram::unbound()
        .unwrap()
        .send_to(&bytes, daemon.root.join("run/hooks.sock"))
        .unwrap();
    daemon.wait_for(|| daemon.metric("malformed") == 1);
    daemon.send_json(run_start("marker"));
    daemon.wait_for(|| !daemon.targets().is_empty());
    let targets = daemon.targets();
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["agent"], "aider");
}

#[test]
fn should_bind_a_row_to_a_live_pid_and_end_it_when_the_process_dies() {
    let daemon = Daemon::start("bound");
    let mut child = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    let key = switchboard::process::key_for_pid(child.id() as i32).unwrap();
    let mut start = run_start("bound");
    start["pid"] = json!(key.pid);
    start["starttime"] = json!(key.starttime);
    daemon.send_json(start);
    daemon.wait_for(|| !daemon.targets().is_empty());
    let targets = daemon.targets();
    assert_eq!(targets[0]["pid"], key.pid);
    assert_eq!(targets[0]["navigable"], false);
    assert_eq!(targets[0]["tty"], 0);
    child.kill().unwrap();
    child.wait().unwrap();
    daemon.wait_for(|| daemon.targets().is_empty());
}

#[test]
fn should_fall_back_to_a_keyless_row_when_the_claimed_pid_is_foreign() {
    let daemon = Daemon::start("foreign");
    let mut start = run_start("foreign");
    let foreign = common::foreign_process();
    start["pid"] = json!(foreign.pid);
    start["starttime"] = json!(
        switchboard::process::key_for_pid(foreign.pid)
            .unwrap()
            .starttime
    );
    daemon.send_json(start);
    daemon.wait_for(|| !daemon.targets().is_empty());
    assert!(daemon.targets()[0]["pid"].is_null());
    assert!(daemon.targets()[0]["serial"].is_u64());
}

#[test]
fn should_list_a_row_when_scripts_report_send_sends_a_run_start() {
    let daemon = Daemon::start("script");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/report-send");
    let send = |args: &[&str]| {
        let status = std::process::Command::new(&script)
            .args(args)
            .envs(env(&daemon.root))
            .status()
            .unwrap();
        assert!(status.success());
    };
    send(&["aider", "viascript", "RunStart", "a label"]);
    daemon.wait_for(|| !daemon.targets().is_empty());
    let targets = daemon.targets();
    assert_eq!(targets[0]["agent"], "aider");
    assert_eq!(targets[0]["title"], "a label");
    send(&["aider", "viascript", "SessionEnd"]);
    daemon.wait_for(|| daemon.targets().is_empty());
}

#[test]
fn should_exit_nonzero_when_scripts_report_send_has_no_socket_or_bad_arguments() {
    let root = temp("script-nosock");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/report-send");
    let run = |args: &[&str]| {
        std::process::Command::new(&script)
            .args(args)
            .envs(env(&root))
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(!run(&["aider", "x", "RunStart"]));
    assert!(!run(&["aider"]));
    let _ = std::fs::remove_dir_all(root);
}

const THREE: Duration = Duration::from_secs(3);

fn harnesses_for(tool: &Tool) -> String {
    format!("pbtool {}\n", tool.comm)
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_show_a_custom_reported_row_when_a_configured_comm_runs_on_a_pty() {
    let tool = Tool::sleep();
    let daemon = Daemon::start_with("custom-row", Some(&harnesses_for(&tool)));
    let pty = Pty::spawn(&tool, &["300"], &[]);
    within(THREE, || daemon.row(pty.pid).is_some());
    let row = daemon.row(pty.pid).unwrap();
    assert_eq!(row["agent"], "pbtool");
    assert_eq!(row["navigable"], true);
    assert_ne!(row["tty"], 0);
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_end_the_custom_row_when_the_custom_process_is_killed() {
    let tool = Tool::sleep();
    let daemon = Daemon::start_with("custom-death", Some(&harnesses_for(&tool)));
    let mut pty = Pty::spawn(&tool, &["300"], &[]);
    within(THREE, || daemon.row(pty.pid).is_some());
    pty.finish();
    within(THREE, || daemon.row(pty.pid).is_none());
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_mark_the_custom_row_suspended_when_stopped_and_clear_it_when_continued() {
    let tool = Tool::sleep();
    let daemon = Daemon::start_with("custom-stop", Some(&harnesses_for(&tool)));
    let pty = Pty::spawn(&tool, &["300"], &[]);
    within(THREE, || daemon.row(pty.pid).is_some());
    pty.signal(rustix::process::Signal::STOP);
    within(THREE, || {
        daemon.row(pty.pid).is_some_and(|r| r["suspended"] == true)
    });
    pty.signal(rustix::process::Signal::CONT);
    within(THREE, || {
        daemon.row(pty.pid).is_some_and(|r| r["suspended"] == false)
    });
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_start_and_log_each_skipped_line_when_the_harnesses_file_has_bad_lines() {
    let tool = Tool::sleep();
    let text = format!("BAD line here\n{}Claude x\n", harnesses_for(&tool));
    let daemon = Daemon::start_with("custom-bad", Some(&text));
    let log = daemon.stderr();
    assert!(log.contains("harnesses line 1 skipped: bad name"), "{log}");
    assert!(log.contains("harnesses line 3 skipped: bad name"), "{log}");
    assert!(!log.contains("line 2"), "{log}");
    let pty = Pty::spawn(&tool, &["300"], &[]);
    within(THREE, || daemon.row(pty.pid).is_some());
}

#[test]
fn should_refuse_to_start_naming_the_file_when_the_harnesses_file_is_not_utf8() {
    let root = temp("custom-utf8");
    std::fs::write(root.join("harnesses"), [0xff, 0xfe, b'\n']).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"))
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .envs(env(&root))
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    assert!(stderr.contains("harnesses"), "{stderr}");
    assert!(!root.join("run/events.sock").exists());
    let _ = std::fs::remove_dir_all(root);
}

fn datagram(source: &str, id: &str, pid: i32) -> Value {
    json!({"v": 1, "source": source, "session_id": id, "event": "RunStart",
        "pid": pid, "starttime": switchboard::process::key_for_pid(pid).unwrap().starttime})
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_join_the_discovered_row_when_a_datagram_names_the_configured_source_and_pid() {
    let tool = Tool::sleep();
    let daemon = Daemon::start_with("custom-join", Some(&harnesses_for(&tool)));
    let pty = Pty::spawn(&tool, &["300"], &[]);
    daemon.send_json(datagram("pbtool", "abc", pty.pid));
    within(THREE, || {
        daemon
            .row(pty.pid)
            .is_some_and(|r| r["session"] == "pbtool:abc")
    });
    let row = daemon.row(pty.pid).unwrap();
    assert_eq!(row["navigable"], true);
    assert_ne!(row["tty"], 0);
    let list = daemon.command("list").unwrap();
    let count = list["targets"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|t| t["pid"] == pty.pid)
        .count();
    assert_eq!(count, 1);
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_not_let_another_source_claim_a_configured_process() {
    let tool = Tool::sleep();
    let daemon = Daemon::start_with("custom-claim", Some(&harnesses_for(&tool)));
    let pty = Pty::spawn(&tool, &["300"], &[]);
    within(THREE, || daemon.row(pty.pid).is_some());
    daemon.send_json(datagram("other", "abc", pty.pid));
    within(THREE, || daemon.reported_row("other").is_some());
    assert_eq!(daemon.row(pty.pid).unwrap()["agent"], "pbtool");
    assert_ne!(daemon.row(pty.pid).unwrap()["session"], "other:abc");
}
