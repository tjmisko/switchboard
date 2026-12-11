#![cfg(unix)]
#![cfg_attr(not(target_os = "linux"), allow(unused_imports, dead_code))]
mod common;
use common::{Pty, Tool, within};
use serde_json::{Value, json};
use std::{
    os::unix::net::UnixDatagram,
    path::{Path, PathBuf},
    time::Duration,
};

const THREE: Duration = Duration::from_secs(3);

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
    fn start(root: &Path, record: Option<&str>) -> Self {
        let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_switchboard"));
        command
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(env(root))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        if let Some(record) = record {
            command.env("SWITCHBOARD_RECORD", record);
        }
        let daemon = Self {
            child: command.spawn().unwrap(),
            root: root.into(),
        };
        within(THREE, || daemon.command("metrics").is_some());
        daemon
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

    fn row(&self, pid: i32) -> Option<Value> {
        self.command("list")?["targets"]
            .as_array()?
            .iter()
            .find(|t| t["pid"] == pid)
            .cloned()
    }

    fn send_json(&self, value: Value) {
        let socket = UnixDatagram::unbound().unwrap();
        socket
            .send_to(
                value.to_string().as_bytes(),
                self.root.join("run/events.sock"),
            )
            .unwrap();
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let pid = rustix::process::Pid::from_child(&self.child);
        let _ = rustix::process::kill_process(pid, rustix::process::Signal::INT);
        let _ = self.child.wait();
    }
}

// Needs a process renamed to an arbitrary comm, which macOS cannot make (strategy log row 11).
#[cfg(target_os = "linux")]
#[test]
fn should_rediscover_a_running_session_with_unknown_status_when_restarted_with_history_off() {
    let root = common::temp("history-off");
    for dir in ["run", "state", "projects", "sessions"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let tool = Tool::sleep();
    std::fs::write(root.join("harnesses"), format!("pbtool {}\n", tool.comm)).unwrap();
    let pty = Pty::spawn(&tool, &["300"], &[]);
    let started = switchboard::process::key_for_pid(pty.pid)
        .unwrap()
        .starttime;
    {
        let daemon = Daemon::start(&root, None);
        within(THREE, || daemon.row(pty.pid).is_some());
        daemon.send_json(
            json!({"v": 1, "source": "pbtool", "session_id": "abc", "event": "RunStart",
            "pid": pty.pid, "starttime": started}),
        );
        within(THREE, || {
            daemon
                .row(pty.pid)
                .is_some_and(|r| r["status_name"] == "working")
        });
    }
    let before = std::fs::metadata(root.join("state/history.sqlite"))
        .map(|m| m.len())
        .ok();
    let daemon = Daemon::start(&root, Some("nothing"));
    within(THREE, || daemon.row(pty.pid).is_some());
    let row = daemon.row(pty.pid).unwrap();
    assert_eq!(row["status_name"], "unknown");
    assert_ne!(row["session"], "pbtool:abc");
    let after = std::fs::metadata(root.join("state/history.sqlite"))
        .map(|m| m.len())
        .ok();
    assert_eq!(after, before);
    drop(daemon);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn should_not_create_the_database_when_the_daemon_runs_with_history_off() {
    let root = common::temp("history-off-file");
    for dir in ["run", "state", "projects", "sessions"] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
    }
    let daemon = Daemon::start(&root, Some("nothing"));
    drop(daemon);
    assert!(!root.join("state/history.sqlite").exists());
    let _ = std::fs::remove_dir_all(root);
}
