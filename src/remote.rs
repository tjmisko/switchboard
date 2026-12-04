//! SSH stream per federated host; implements reconnect and backoff.

use crate::federation::{self, Bindings, Hosts, Line, PaneId, Read, RemoteView, render};
use crate::{model::events::Place, stream::MAX_LINE};
use std::{collections::HashMap, io, path::Path, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, BufReader},
    process::Command,
    sync::{mpsc, oneshot, watch},
};

const MAX_STDERR: usize = 4096;
const MAX_STDERR_LINE: usize = 200;
const HUB_QUEUE: usize = 64;
const HUB_TICK: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_millis(federation::SILENT_MS as u64);
const BACKOFF_FIRST: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

pub enum Msg {
    Line {
        host: String,
        line: Line,
    },
    Down {
        host: String,
        reason: String,
    },
    Bind {
        value: String,
        pane: PaneId,
        reply: oneshot::Sender<Result<(), String>>,
    },
    Panes(HashMap<PaneId, Option<Place>>),
}

#[derive(Clone)]
pub struct Link {
    pub hub: mpsc::Sender<Msg>,
    pub view: watch::Receiver<Arc<RemoteView>>,
}

pub fn start(hosts: Vec<String>) -> (Link, Vec<tokio::task::AbortHandle>) {
    let (hub, inbox) = mpsc::channel(HUB_QUEUE);
    let (out, view) = watch::channel(Arc::new(RemoteView::default()));
    let ticking = !hosts.is_empty();
    let key_dir =
        std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".ssh");
    let mut handles =
        vec![tokio::spawn(run(Hosts::new(&hosts), ticking, inbox, out)).abort_handle()];
    for host in hosts {
        let hub = hub.clone();
        let key_dir = key_dir.clone();
        handles.push(
            tokio::spawn(subscribe(host.clone(), hub, move || {
                ssh_command(&host, &key_dir)
            }))
            .abort_handle(),
        );
    }
    (Link { hub, view }, handles)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub async fn run(
    mut hosts: Hosts,
    ticking: bool,
    mut inbox: mpsc::Receiver<Msg>,
    out: watch::Sender<Arc<RemoteView>>,
) {
    let mut bindings = Bindings::default();
    let mut panes = HashMap::new();
    let mut revision = 0;
    let mut tick = tokio::time::interval(HUB_TICK);
    loop {
        tokio::select! {
            message = inbox.recv() => {
                let Some(message) = message else { return };
                let at = now();
                let before = hosts.statuses();
                match message {
                    Msg::Line { host, line } => {
                        hosts.apply(&host, line, at);
                        bindings.retry(&hosts, at);
                    }
                    Msg::Down { host, reason } => hosts.disconnected(&host, &reason, at),
                    Msg::Bind { value, pane, reply } => {
                        let result = bindings.bind(&hosts, &value, pane, at);
                        let _ = reply.send(result.map(|_| ()).map_err(|e| e.to_string()));
                    }
                    Msg::Panes(map) => panes = map,
                }
                for (was, is) in before.iter().zip(hosts.statuses().iter()) {
                    if let Some(line) = federation::transition_log(was, is) {
                        eprintln!("{line}");
                    }
                }
            }
            _ = tick.tick(), if ticking => {
                hosts.expire(now());
                bindings.retry(&hosts, now());
            }
        }
        bindings.prune(&hosts);
        let rows = render(&hosts, &bindings, &panes, now());
        let statuses = hosts.statuses();
        out.send_if_modified(|view| {
            if view.rows == rows && view.hosts == statuses {
                return false;
            }
            revision += 1;
            *view = Arc::new(RemoteView {
                revision,
                rows,
                hosts: statuses.clone(),
            });
            true
        });
    }
}

pub fn ssh_command(host: &str, key_dir: &Path) -> Result<Command, String> {
    let key = key_dir.join(format!("switchboard_{host}"));
    if !key.exists() {
        return Err(format!(
            "no key at ~/.ssh/switchboard_{host}; see docs/federation.md"
        ));
    }
    let mut command = Command::new("ssh");
    command
        .args([
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=15",
            "-o",
            "ServerAliveCountMax=2",
            "-o",
            "IdentitiesOnly=yes",
        ])
        .arg("-i")
        .arg(&key)
        .arg("--")
        .arg(host)
        .arg(format!("~/.local/bin/{}", crate::config::NAME))
        .arg("stream");
    Ok(command)
}

pub fn next_backoff(current: Duration) -> Duration {
    (current * 2).min(BACKOFF_MAX)
}

pub enum Ending {
    Eof { accepted: u64 },
    Silent { accepted: u64 },
    Unrestricted,
    Spawn(String),
}

pub struct Ended {
    pub ending: Ending,
    pub status: Option<i32>,
    pub stderr: String,
}

impl Ended {
    pub fn accepted(&self) -> u64 {
        match self.ending {
            Ending::Eof { accepted } | Ending::Silent { accepted } => accepted,
            Ending::Unrestricted | Ending::Spawn(_) => 0,
        }
    }
}

pub fn last_line(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let line = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or_default();
    line.chars()
        .filter(|c| !c.is_control())
        .take(MAX_STDERR_LINE)
        .collect()
}

pub fn down_reason(host: &str, ending: &Ending, status: Option<i32>, stderr: &str) -> String {
    let key = format!("~/.ssh/switchboard_{host}");
    match ending {
        Ending::Spawn(error) => return format!("cannot start ssh: {error}"),
        Ending::Unrestricted => {
            return format!(
                "{host} logged in without the restricted key: its authorized_keys line lacks command=, or ~/.ssh/config offers another IdentityFile"
            );
        }
        Ending::Silent { .. } => {
            return format!("{host} went silent for {}s", federation::SILENT_MS / 1000);
        }
        Ending::Eof { .. } => {}
    }
    let says = |text: &str| stderr.contains(text);
    if says("Permission denied (publickey") {
        return format!("ssh refused the key: is {key}.pub in {host}'s authorized_keys?");
    }
    if says("Host key verification failed") {
        return format!("{host} is not in known_hosts: ssh to it once by hand");
    }
    if says("Could not resolve hostname") {
        return format!("cannot resolve {host}");
    }
    if says("Connection refused") || says("timed out") {
        return format!("cannot reach {host}: {stderr}");
    }
    if says("Switchboard daemon is not running") || says("switchboard daemon is not running") {
        return format!("the Switchboard daemon is not running on {host}");
    }
    if says("command not found") || (says("No such file") && says("switchboard")) {
        return format!("Switchboard is not installed on {host}");
    }
    if let Ending::Eof { accepted } = ending
        && *accepted > 0
    {
        return format!("stream from {host} ended");
    }
    let exit = match status {
        Some(code) => format!("ssh exited with status {code}"),
        None => "ssh was killed by a signal".to_owned(),
    };
    if stderr.is_empty() {
        return exit;
    }
    format!("{exit}: {stderr}")
}

async fn keep_tail(mut stderr: tokio::process::ChildStderr) -> Vec<u8> {
    let mut tail: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stderr.read(&mut chunk).await {
            Ok(0) | Err(_) => return tail,
            Ok(n) => {
                tail.extend_from_slice(&chunk[..n]);
                if tail.len() > MAX_STDERR {
                    tail.drain(..tail.len() - MAX_STDERR);
                }
            }
        }
    }
}

pub async fn session(host: &str, command: Command, hub: &mpsc::Sender<Msg>) -> io::Result<u64> {
    match session_report(host, command, hub).await {
        Ended {
            ending: Ending::Spawn(error),
            ..
        } => Err(io::Error::other(error)),
        ended => Ok(ended.accepted()),
    }
}

pub async fn session_report(host: &str, command: Command, hub: &mpsc::Sender<Msg>) -> Ended {
    session_report_within(host, command, hub, READ_TIMEOUT).await
}

pub async fn session_report_within(
    host: &str,
    mut command: Command,
    hub: &mpsc::Sender<Msg>,
    read_timeout: Duration,
) -> Ended {
    let spawned = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let spawn_failed = |error: String| Ended {
        ending: Ending::Spawn(error),
        status: None,
        stderr: String::new(),
    };
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => return spawn_failed(error.to_string()),
    };
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        return spawn_failed("no pipes".into());
    };
    let drain = tokio::spawn(keep_tail(stderr));
    let mut reader = BufReader::new(stdout);
    let mut accepted = 0;
    let mut silent = false;
    let mut unrestricted = false;
    loop {
        let read =
            tokio::time::timeout(read_timeout, federation::read_line(&mut reader, MAX_LINE)).await;
        let bytes = match read {
            Ok(Ok(Read::Line(bytes))) => bytes,
            Ok(Ok(Read::TooLong)) => continue,
            Ok(Ok(Read::Eof)) | Ok(Err(_)) => break,
            Err(_) => {
                silent = true;
                break;
            }
        };
        let Ok(line) = federation::parse_line(&bytes) else {
            continue;
        };
        let forced = match &line {
            Line::Snapshot { forced, .. } | Line::Heartbeat { forced, .. } => *forced,
        };
        if !forced {
            unrestricted = true;
            break;
        }
        let message = Msg::Line {
            host: host.to_owned(),
            line,
        };
        if hub.send(message).await.is_err() {
            break;
        }
        accepted += 1;
    }
    let exited = if silent || unrestricted {
        None
    } else {
        tokio::time::timeout(Duration::from_secs(1), child.wait())
            .await
            .ok()
    };
    let status = match exited {
        Some(waited) => waited.ok().and_then(|s| s.code()),
        None => {
            let _ = child.start_kill();
            child.wait().await.ok().and_then(|s| s.code())
        }
    };
    let mut drain = drain;
    let stderr = match tokio::time::timeout(Duration::from_secs(1), &mut drain).await {
        Ok(Ok(bytes)) => last_line(&bytes),
        _ => {
            drain.abort();
            String::new()
        }
    };
    let ending = if unrestricted {
        Ending::Unrestricted
    } else if silent {
        Ending::Silent { accepted }
    } else {
        Ending::Eof { accepted }
    };
    Ended {
        ending,
        status,
        stderr,
    }
}

pub async fn subscribe(
    host: String,
    hub: mpsc::Sender<Msg>,
    command: impl Fn() -> Result<Command, String>,
) {
    let mut backoff = BACKOFF_FIRST;
    loop {
        let (accepted, reason) = match command() {
            Ok(command) => {
                let ended = session_report(&host, command, &hub).await;
                (
                    ended.accepted(),
                    down_reason(&host, &ended.ending, ended.status, &ended.stderr),
                )
            }
            Err(reason) => (0, reason),
        };
        if hub
            .send(Msg::Down {
                host: host.clone(),
                reason,
            })
            .await
            .is_err()
        {
            return;
        }
        if accepted > 0 {
            backoff = BACKOFF_FIRST;
        }
        tokio::time::sleep(backoff).await;
        backoff = next_backoff(backoff);
    }
}
