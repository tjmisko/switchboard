//! Reads old transcripts in a subprocess, so the daemon only ever reads what is new. Holds the
//! subprocess and the supervisor that runs it.

use crate::{
    config,
    model::bursts::Segments,
    model::events::{ChildObservation, Event, EventKind},
    process::ProcessKey,
    transcript::{
        Writer, agent_label, agent_transcripts, call_details, call_events, entries, epoch, lines,
        safe_id, segment_events, usage,
    },
    wire,
};
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::sync::mpsc;

const BATCH: u64 = 64;
const PAUSE: Duration = Duration::from_millis(10);
const TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackfillRequest {
    pub key: ProcessKey,
    pub session: String,
    pub dir: PathBuf,
    pub run: Option<PathBuf>,
}

impl BackfillRequest {
    pub fn args(&self) -> Vec<String> {
        let mut args = vec![
            "backfill".to_owned(),
            "--pid".into(),
            self.key.pid.to_string(),
            "--start".into(),
            self.key.starttime.to_string(),
            "--boot".into(),
            self.key.boot.to_string(),
            "--session".into(),
            self.session.clone(),
            self.dir.display().to_string(),
        ];
        if let Some(run) = &self.run {
            args.push(run.display().to_string());
        }
        args
    }

    pub fn parse(args: &[String]) -> io::Result<Self> {
        let invalid = |what: &str| io::Error::other(format!("backfill: {what}"));
        let (mut pid, mut start, mut boot, mut session) = (None, None, None, None);
        let mut paths = Vec::new();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let flag = matches!(arg.as_str(), "--pid" | "--start" | "--boot" | "--session");
            if !flag {
                paths.push(PathBuf::from(arg));
                continue;
            }
            let value = args.next().ok_or_else(|| invalid("missing value"))?;
            match arg.as_str() {
                "--pid" => pid = value.parse().ok(),
                "--start" => start = value.parse().ok(),
                "--boot" => boot = value.parse().ok(),
                _ => session = Some(value.clone()),
            }
        }
        let (Some(pid), Some(starttime), Some(boot), Some(session)) = (pid, start, boot, session)
        else {
            return Err(invalid("--pid --start --boot --session are required"));
        };
        let mut paths = paths.into_iter();
        let Some(dir) = paths.next() else {
            return Err(invalid("session dir is required"));
        };
        let run = paths.next();
        if paths.next().is_some() {
            return Err(invalid("too many paths"));
        }
        Ok(Self {
            key: ProcessKey {
                pid,
                starttime,
                boot,
            },
            session,
            dir,
            run,
        })
    }
}

pub fn pause_after(sent: u64) -> Option<Duration> {
    (sent > 0 && sent.is_multiple_of(BATCH)).then_some(PAUSE)
}

pub fn marker_dir() -> PathBuf {
    config::runtime_dir().join("backfill-workflows-v2")
}

pub fn read_marker(dir: &Path, session: &str) -> Option<i64> {
    std::fs::read_to_string(dir.join(session))
        .ok()?
        .trim()
        .parse()
        .ok()
}

pub fn full_needed(marker: Option<i64>, transcript: Option<i64>, session_dir: Option<i64>) -> bool {
    let Some(marker) = marker else {
        return true;
    };
    transcript.is_some_and(|t| t > marker) || session_dir.is_some_and(|d| d > marker)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn run_dirs(session_dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(session_dir.join("subagents/workflows")) else {
        return Vec::new();
    };
    entries
        .take(512)
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with("wf_") && safe_id(n))
        })
        .map(|e| e.path())
        .collect()
}

fn root(request: &BackfillRequest, send: &mut impl FnMut(Event)) {
    let mut transcript = request.dir.clone().into_os_string();
    transcript.push(".jsonl");
    let at = now();
    let mut found = Vec::new();
    let mut details = HashMap::new();
    lines(Path::new(&transcript), 0, |value| {
        if let Some(event) = usage(&value, request.key, &request.session, "", at) {
            send(event);
        }
        found.extend(entries(&value));
        details.extend(call_details(&value));
    });
    let writer = Writer {
        key: request.key.into(),
        session: &request.session,
        id: "",
        label: None,
    };
    let (next, events) = segment_events(&found, &Segments::default(), &writer, at);
    events.into_iter().for_each(&mut *send);
    call_events(&next, &details, &HashSet::new(), &writer, at)
        .into_iter()
        .for_each(send);
}

fn agents(request: &BackfillRequest, dir: &Path, send: &mut impl FnMut(Event)) {
    let run_id = dir
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|id| id.starts_with("wf_") && safe_id(id));
    let journal = run_id
        .map(|_| crate::claude::workflows::journal(dir))
        .unwrap_or_default();
    let snapshot = run_id.and_then(|id| crate::claude::workflows::snapshot(&request.dir, id));
    let terminal = snapshot.is_some();
    let mut bounds: Option<(i64, i64)> = None;
    for (id, path) in agent_transcripts(dir) {
        let at = now();
        let prefix = format!("{id}:");
        let mut span: Option<(i64, i64)> = None;
        let mut found = Vec::new();
        let mut details = HashMap::new();
        lines(&path, 0, |value| {
            if let Some(time) = epoch(&value["timestamp"]) {
                span = Some(span.map_or((time, time), |(a, b)| (a.min(time), b.max(time))));
            }
            if let Some(event) = usage(&value, request.key, &request.session, &prefix, at) {
                send(event);
            }
            if run_id.is_none() {
                found.extend(entries(&value));
                details.extend(call_details(&value));
            }
        });
        let Some((start, last_activity)) = span else {
            continue;
        };
        bounds = Some(bounds.map_or((start, last_activity), |(a, b)| {
            (a.min(start), b.max(last_activity))
        }));
        let child = ChildObservation {
            key: request.key.into(),
            session: request.session.clone(),
            label: agent_label(dir, &id),
            id: id.clone(),
            start,
            last_activity,
            end: Some(last_activity),
            blocking: false,
            in_flight: false,
        };
        if let Some(run) = run_id {
            let mut worker = crate::claude::workflows::metadata(dir, &request.session, run, &id);
            let entry = journal.get(&id);
            if let Some(entry) = entry {
                if worker.description.is_empty() {
                    worker.description = entry.label.clone();
                }
                if worker.phase.is_empty() {
                    worker.phase = entry.phase.clone();
                }
            }
            let live = !terminal
                && !entry.is_some_and(|entry| entry.ended)
                && at - last_activity <= 30 * 60_000;
            let child = ChildObservation {
                end: if live { None } else { Some(last_activity) },
                ..child
            };
            send(Event {
                at,
                kind: EventKind::WorkerObserved { child, worker },
            });
            continue;
        }
        let label = child.label.clone();
        let writer = Writer {
            key: request.key.into(),
            session: &request.session,
            id: &id,
            label: Some(&label),
        };
        let (next, events) = segment_events(&found, &Segments::default(), &writer, at);
        call_events(&next, &details, &HashSet::new(), &writer, at)
            .into_iter()
            .for_each(&mut *send);
        for event in events {
            let EventKind::ChildObserved(burst) = event.kind else {
                send(event);
                continue;
            };
            let end = Some(burst.end.unwrap_or(burst.last_activity));
            send(Event {
                at,
                kind: EventKind::ChildObserved(ChildObservation { end, ..burst }),
            });
        }
    }
    if let (Some(id), Some((start, last))) = (run_id, bounds) {
        let snapshot = crate::claude::workflows::snapshot(&request.dir, id);
        let terminal = snapshot.is_some();
        let snapshot_time =
            std::fs::metadata(request.dir.join("workflows").join(format!("{id}.json")))
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64);
        let start = snapshot
            .as_ref()
            .and_then(|v| v["startTime"].as_i64())
            .unwrap_or(start)
            .min(start);
        let end = if terminal {
            snapshot_time.or(Some(last))
        } else if now() - last > 30 * 60_000 {
            Some(last)
        } else {
            None
        };
        let run = crate::model::workflows::Run {
            session: request.session.clone(),
            id: id.into(),
            updated_at: now(),
            label: snapshot
                .as_ref()
                .and_then(|v| v["workflowName"].as_str())
                .unwrap_or("workflow")
                .chars()
                .take(128)
                .collect(),
            start,
            last_activity: end.unwrap_or(last).max(last),
            end,
            status: snapshot
                .as_ref()
                .and_then(|v| v["status"].as_str())
                .unwrap_or(if end.is_none() { "running" } else { "unknown" })
                .into(),
        };
        send(Event {
            at: now(),
            kind: EventKind::WorkflowObserved {
                key: request.key.into(),
                run,
            },
        });
    }
}

pub fn emit(request: &BackfillRequest, send: &mut impl FnMut(Event)) {
    // A pi session is one file, not a directory.
    if request.dir.extension().is_some_and(|ext| ext == "jsonl") {
        crate::pi::backfill(request, send);
        return;
    }
    if let Some(run) = &request.run {
        agents(request, run, send);
        return;
    }
    root(request, send);
    agents(request, &request.dir.join("subagents"), send);
    for run in run_dirs(&request.dir) {
        agents(request, &run, send);
    }
}

pub fn run(args: &[String]) -> io::Result<()> {
    let request = BackfillRequest::parse(args)?;
    let socket = crate::ipc::record_sender()?;
    let target = config::hooks_socket();
    let mut sent = 0;
    let mut failed = None;
    emit(&request, &mut |event| {
        if failed.is_some() {
            return;
        }
        let Ok(bytes) = wire::encode(&event) else {
            return;
        };
        if let Err(error) =
            crate::ipc::send_record(&socket, &bytes, &target, Duration::from_secs(5))
        {
            failed = Some(error);
            return;
        }
        sent += 1;
        if let Some(pause) = pause_after(sent) {
            std::thread::sleep(pause);
        }
    });
    failed.map_or(Ok(()), Err)
}

fn command(exe: &Path, request: &BackfillRequest, niced: bool) -> tokio::process::Command {
    let mut command = if niced {
        let mut command = tokio::process::Command::new("nice");
        command.args(["-n", "10"]).arg(exe);
        command
    } else {
        tokio::process::Command::new(exe)
    };
    command
        .args(request.args())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .kill_on_drop(true);
    command
}

pub async fn supervise(mut requests: mpsc::UnboundedReceiver<BackfillRequest>, markers: PathBuf) {
    let mut warned = false;
    while let Some(request) = requests.recv().await {
        let started = now();
        let Ok(exe) = std::env::current_exe() else {
            eprintln!("backfill: cannot find own executable");
            continue;
        };
        let mut child = match command(&exe, &request, true).spawn() {
            Ok(child) => child,
            Err(error) => {
                if !warned {
                    eprintln!("backfill: cannot run nice, running without it: {error}");
                    warned = true;
                }
                match command(&exe, &request, false).spawn() {
                    Ok(child) => child,
                    Err(error) => {
                        eprintln!("backfill {}: {error}", request.session);
                        continue;
                    }
                }
            }
        };
        let status = match tokio::time::timeout(TIMEOUT, child.wait()).await {
            Ok(status) => status,
            Err(_) => {
                let _ = child.kill().await;
                eprintln!("backfill {}: timed out", request.session);
                continue;
            }
        };
        match status {
            Ok(status) if status.success() => {}
            Ok(status) => {
                eprintln!("backfill {}: {status}", request.session);
                continue;
            }
            Err(error) => {
                eprintln!("backfill {}: {error}", request.session);
                continue;
            }
        }
        if request.run.is_some() {
            continue;
        }
        let written = std::fs::create_dir_all(&markers)
            .and_then(|()| std::fs::write(markers.join(&request.session), started.to_string()));
        if let Err(error) = written {
            eprintln!("backfill marker {}: {error}", request.session);
        }
    }
}
