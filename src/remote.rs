use crate::federation::{
    self, Bindings, Hosts, Line, PaneId, Read, RemoteView, render,
};
use crate::{model::events::Place, stream::MAX_LINE};
use std::{collections::HashMap, io, path::Path, sync::Arc, time::Duration};
use tokio::{
    io::BufReader,
    process::Command,
    sync::{mpsc, oneshot, watch},
};

const HUB_QUEUE: usize = 64;
const HUB_TICK: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_millis(federation::SILENT_MS as u64);
const BACKOFF_FIRST: Duration = Duration::from_secs(1);
const BACKOFF_MAX: Duration = Duration::from_secs(30);

pub enum Msg {
    Line { host: String, line: Line },
    Down { host: String },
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
    let key_dir = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".ssh");
    let mut handles = vec![tokio::spawn(run(Hosts::new(&hosts), ticking, inbox, out)).abort_handle()];
    for host in hosts {
        let hub = hub.clone();
        let key_dir = key_dir.clone();
        handles.push(tokio::spawn(subscribe(host.clone(), hub, move || ssh_command(&host, &key_dir))).abort_handle());
    }
    (Link { hub, view }, handles)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub async fn run(mut hosts: Hosts, ticking: bool, mut inbox: mpsc::Receiver<Msg>, out: watch::Sender<Arc<RemoteView>>) {
    let mut bindings = Bindings::default();
    let mut panes = HashMap::new();
    let mut revision = 0;
    let mut tick = tokio::time::interval(HUB_TICK);
    loop {
        tokio::select! {
            message = inbox.recv() => {
                let Some(message) = message else { return };
                let at = now();
                match message {
                    Msg::Line { host, line } => {
                        hosts.apply(&host, line, at);
                        bindings.retry(&hosts, at);
                    }
                    Msg::Down { host } => hosts.disconnected(&host),
                    Msg::Bind { value, pane, reply } => {
                        let result = bindings.bind(&hosts, &value, pane, at);
                        let _ = reply.send(result.map(|_| ()).map_err(|e| e.to_string()));
                    }
                    Msg::Panes(map) => panes = map,
                }
            }
            _ = tick.tick(), if ticking => {
                hosts.expire(now());
                bindings.retry(&hosts, now());
            }
        }
        bindings.prune(&hosts);
        let rows = render(&hosts, &bindings, &panes, now());
        out.send_if_modified(|view| {
            if view.rows == rows {
                return false;
            }
            revision += 1;
            *view = Arc::new(RemoteView { revision, rows });
            true
        });
    }
}

pub fn ssh_command(host: &str, key_dir: &Path) -> Result<Command, String> {
    let key = key_dir.join(format!("switchboard_{host}"));
    if !key.exists() {
        return Err(format!("no key at ~/.ssh/switchboard_{host}; see README, Federation"));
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

pub async fn session(host: &str, mut command: Command, hub: &mpsc::Sender<Msg>) -> io::Result<u64> {
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let stdout = child.stdout.take().ok_or_else(|| io::Error::other("no stdout"))?;
    let mut reader = BufReader::new(stdout);
    let mut accepted = 0;
    loop {
        let read = tokio::time::timeout(READ_TIMEOUT, federation::read_line(&mut reader, MAX_LINE)).await;
        let bytes = match read {
            Ok(Ok(Read::Line(bytes))) => bytes,
            Ok(Ok(Read::TooLong)) => continue,
            Ok(Ok(Read::Eof)) | Ok(Err(_)) | Err(_) => break,
        };
        let Ok(line) = federation::parse_line(&bytes) else {
            continue;
        };
        let message = Msg::Line { host: host.to_owned(), line };
        if hub.send(message).await.is_err() {
            break;
        }
        accepted += 1;
    }
    let _ = child.start_kill();
    let _ = child.wait().await;
    Ok(accepted)
}

pub async fn subscribe(host: String, hub: mpsc::Sender<Msg>, command: impl Fn() -> Result<Command, String>) {
    let mut backoff = BACKOFF_FIRST;
    loop {
        let accepted = match command() {
            Ok(command) => session(&host, command, &hub).await.unwrap_or(0),
            Err(_) => 0,
        };
        if hub.send(Msg::Down { host: host.clone() }).await.is_err() {
            return;
        }
        if accepted > 0 {
            backoff = BACKOFF_FIRST;
        }
        tokio::time::sleep(backoff).await;
        backoff = next_backoff(backoff);
    }
}
