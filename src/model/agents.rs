//! Per-agent record and key.

use crate::Process;
use crate::harness::{Harness, Source};
use crate::model::location::Location;
use crate::process::ProcessKey;

const REPORTED_PID: i32 = i32::MAX;
const REPORTED_BOOT: u128 = u128::MAX;

/// Agent key: what makes an agent this agent and not another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AgentKey {
    Process(ProcessKey),
    Reported { serial: u64 },
}

impl From<ProcessKey> for AgentKey {
    fn from(key: ProcessKey) -> Self {
        AgentKey::Process(key)
    }
}

impl AgentKey {
    pub fn process(self) -> Option<ProcessKey> {
        match self {
            AgentKey::Process(key) => Some(key),
            AgentKey::Reported { .. } => None,
        }
    }

    pub fn reported(self) -> bool {
        matches!(self, AgentKey::Reported { .. })
    }

    pub fn parts(self) -> (i32, u64, u128) {
        match self {
            AgentKey::Process(key) => (key.pid, key.starttime, key.boot),
            AgentKey::Reported { serial } => (REPORTED_PID, serial, REPORTED_BOOT),
        }
    }

    pub fn from_parts(pid: i32, starttime: u64, boot: u128) -> AgentKey {
        if boot == REPORTED_BOOT {
            return AgentKey::Reported { serial: starttime };
        }
        AgentKey::Process(ProcessKey {
            pid,
            starttime,
            boot,
        })
    }

    pub fn to_bytes(self) -> [u8; 28] {
        let (pid, starttime, boot) = self.parts();
        let mut out = [0; 28];
        out[..4].copy_from_slice(&pid.to_le_bytes());
        out[4..12].copy_from_slice(&starttime.to_le_bytes());
        out[12..].copy_from_slice(&boot.to_le_bytes());
        out
    }

    pub fn from_bytes(bytes: [u8; 28]) -> AgentKey {
        AgentKey::from_parts(
            i32::from_le_bytes(bytes[..4].try_into().unwrap()),
            u64::from_le_bytes(bytes[4..12].try_into().unwrap()),
            u128::from_le_bytes(bytes[12..].try_into().unwrap()),
        )
    }
}

/// Host: what an agent runs as, and so how it is known and how it ends.
#[derive(Debug, Clone)]
pub enum Host {
    Process(Process),
    Reported { source: Source, serial: u64 },
}

/// Agent: one running instance of a harness.
#[derive(Debug, Clone)]
pub struct Agent {
    pub title: String,
    pub project: String,
    pub host: Host,
    pub harness: Harness,
    pub cwd: Option<std::path::PathBuf>,
    pub location: Option<Location>,
    pub observed_at: i64,
    pub ended_at: Option<i64>,
    pub session: Option<String>,
    pub spans: crate::model::spans::Spans,
    pub previous: Vec<(String, crate::model::spans::Spans)>,
    pub session_started_at: i64,
    pub session_bound_at: i64,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub model_from_usage: bool,
    pub parent: Option<ProcessKey>,
}

impl Agent {
    pub fn new(process: Process, at: i64) -> Self {
        let location = (process.tty != 0).then_some(Location::Tty(process.tty));
        let (harness, cwd, parent) = (process.harness, process.cwd.clone(), process.parent);
        let mut agent = Self::build(Host::Process(process), harness, cwd, location, at);
        agent.parent = parent;
        agent
    }

    pub fn reported(source: Source, serial: u64, cwd: Option<std::path::PathBuf>, at: i64) -> Self {
        let host = Host::Reported { source, serial };
        Self::build(host, Harness::External(source), cwd, None, at)
    }

    fn build(
        host: Host,
        harness: Harness,
        cwd: Option<std::path::PathBuf>,
        location: Option<Location>,
        at: i64,
    ) -> Self {
        Self {
            title: harness.name().to_string(),
            project: cwd
                .as_deref()
                .and_then(crate::names::lookup)
                .and_then(|name| name.short)
                .or_else(|| {
                    cwd.as_ref()
                        .and_then(|p| p.file_name())
                        .map(|p| p.to_string_lossy().into_owned())
                })
                .unwrap_or_default(),
            host,
            harness,
            cwd,
            location,
            observed_at: at,
            ended_at: None,
            session: None,
            spans: crate::model::spans::Spans::new(harness.rules().wakes),
            previous: Vec::new(),
            session_started_at: at,
            session_bound_at: at,
            provider: None,
            model: None,
            model_from_usage: false,
            parent: None,
        }
    }

    pub fn key(&self) -> AgentKey {
        match &self.host {
            Host::Process(process) => AgentKey::Process(process.process_key()),
            Host::Reported { serial, .. } => AgentKey::Reported { serial: *serial },
        }
    }

    pub fn process(&self) -> Option<&Process> {
        match &self.host {
            Host::Process(process) => Some(process),
            Host::Reported { .. } => None,
        }
    }
}
