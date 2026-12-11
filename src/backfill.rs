//! Reads old transcripts in a subprocess, so the daemon only ever reads what is new. Holds the
//! subprocess and the supervisor that runs it.

use crate::{config, harness::Harness, model::events::Event, process::ProcessKey, wire};
use std::{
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
    pub harness: Harness,
    pub key: ProcessKey,
    pub session: String,
    pub dir: PathBuf,
    pub run: Option<PathBuf>,
}

impl BackfillRequest {
    pub fn args(&self) -> Vec<String> {
        let mut args = vec![
            "backfill".to_owned(),
            "--harness".into(),
            self.harness.process_name().into(),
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
        let mut harness = None;
        let mut paths = Vec::new();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            let flag = matches!(
                arg.as_str(),
                "--harness" | "--pid" | "--start" | "--boot" | "--session"
            );
            if !flag {
                paths.push(PathBuf::from(arg));
                continue;
            }
            let value = args.next().ok_or_else(|| invalid("missing value"))?;
            match arg.as_str() {
                "--harness" => harness = value.parse().ok(),
                "--pid" => pid = value.parse().ok(),
                "--start" => start = value.parse().ok(),
                "--boot" => boot = value.parse().ok(),
                _ => session = Some(value.clone()),
            }
        }
        let (Some(harness), Some(pid), Some(starttime), Some(boot), Some(session)) =
            (harness, pid, start, boot, session)
        else {
            return Err(invalid(
                "--harness --pid --start --boot --session are required",
            ));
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
            harness,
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

pub(crate) fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

pub fn emit(request: &BackfillRequest, send: &mut impl FnMut(Event)) {
    match request.harness {
        Harness::Claude => crate::claude::backfill::backfill(request, send),
        Harness::Pi => crate::pi::backfill(request, send),
        Harness::Codex | Harness::Opencode | Harness::External(_) => {}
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
