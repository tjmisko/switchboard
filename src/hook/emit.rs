//! Builds a hook record and sends it to the daemon.

use crate::{
    claude::{claude_provider, tasks::parse_all},
    harness::{Custom, Harness},
    process::{self, ProcessKey},
    wire,
};
use serde_json::Value;
use std::io::{self, Read};

pub struct Ancestor {
    pub key: ProcessKey,
    pub comm: String,
    pub args: Vec<String>,
    pub tty_nr: i32,
    pub app_server: bool,
}

pub fn pick_root(
    ancestors: impl Iterator<Item = Ancestor>,
    harness: Harness,
    customs: &[Custom],
) -> Option<ProcessKey> {
    for ancestor in ancestors {
        if ancestor.app_server {
            return None;
        }
        let Some((found, _)) = Harness::from_comm(&ancestor.comm, customs)
            .or_else(|| Some((Harness::from_argv0(&ancestor.args)?, None)))
        else {
            continue;
        };
        return (found == harness).then_some(ancestor.key);
    }
    None
}

fn ancestors() -> impl Iterator<Item = Ancestor> {
    let mut pid = std::process::id() as i32;
    let mut steps = 0;
    std::iter::from_fn(move || {
        if steps >= 32 || pid <= 1 {
            return None;
        }
        steps += 1;
        let stat = crate::sys::stat(pid).ok()??;
        let args = crate::sys::cmdline(pid).unwrap_or_default();
        let built_in =
            Harness::from_comm(&stat.comm, &[]).is_some() || Harness::from_argv0(&args).is_some();
        let app_server = built_in && args.iter().any(|arg| arg == "app-server");
        let ancestor = Ancestor {
            key: ProcessKey {
                pid,
                starttime: stat.starttime,
                boot: process::boot_id(),
            },
            comm: stat.comm,
            args,
            tty_nr: stat.tty,
            app_server,
        };
        pid = if stat.ppid == pid { 0 } else { stat.ppid };
        Some(ancestor)
    })
}

fn root(harness: Harness, customs: &[Custom]) -> Option<ProcessKey> {
    pick_root(ancestors(), harness, customs)
}

fn root_by_cwd(harness: Harness, cwd: &std::path::Path, customs: &[Custom]) -> Option<ProcessKey> {
    let mut matches = process::scan_harnesses(customs)?
        .into_iter()
        .filter(|p| p.harness == harness && p.cwd.as_deref() == Some(cwd));
    let only = matches.next()?;
    matches.next().is_none().then(|| only.process_key())
}

pub fn main() {
    let mut stdin = io::stdin().lock();
    let mut bytes = Vec::new();
    let _ = stdin.by_ref().take(65537).read_to_end(&mut bytes);
    let _ = io::copy(&mut stdin, &mut io::sink());
    // An agent started by the summarize command is not a session to track.
    if std::env::var_os(crate::summary::GUARD).is_some() {
        return;
    }
    if bytes.len() > 65536 {
        return;
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        return;
    }
    let customs = crate::harness::load_customs()
        .map(|(customs, _)| customs)
        .unwrap_or_default();
    let Some(harness) = Harness::configured(&args[0], &customs) else {
        return;
    };
    let Ok(mut payload) = serde_json::from_slice::<Value>(&bytes) else {
        return;
    };
    if let Harness::External(source) = harness
        && let Some(id) = payload.get("session_id").and_then(Value::as_str)
        && !id.is_empty()
    {
        payload["session_id"] = format!("{}:{id}", source.as_str()).into();
    }
    if harness == Harness::Claude && payload.get("provider").is_none() {
        payload["provider"] = claude_provider(|name| std::env::var(name).ok()).into();
    }
    let key = root(harness, &customs).or_else(|| {
        if !harness.rules().roots_by_cwd {
            return None;
        }
        let cwd = payload.get("cwd")?.as_str()?;
        root_by_cwd(harness, std::path::Path::new(cwd), &customs)
    });
    let Ok(socket) = crate::wire::record_sender() else {
        return;
    };
    let _ = socket.set_nonblocking(true);
    let events = parse_all(
        &payload,
        &args[1],
        key,
        chrono::Utc::now().timestamp_millis(),
    );
    for record in events {
        let Ok(bytes) = wire::encode(&record) else {
            continue;
        };
        let _ = crate::wire::send_record(
            &socket,
            &bytes,
            &crate::config::hooks_socket(),
            std::time::Duration::from_millis(50),
        );
    }
}
