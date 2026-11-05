use crate::process::{Process, ProcessKey};

#[derive(Debug, Clone)]
pub struct Event {
    pub at: i64,
    pub kind: EventKind,
}

impl Event {
    pub fn now(kind: EventKind) -> Self {
        Self { at: chrono::Utc::now().timestamp_millis(), kind }
    }
}

#[derive(Debug, Clone)]
pub enum EventKind {
    ProcessDetect(Process),
    ProcessDeath(ProcessKey),
    SessionStart { key: ProcessKey, session: String },
    Hook(Hook),
    Tick,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    SessionStart,
    SessionEnd,
    RunStart,
    RunEnd,
    RunFailed,
    AttentionRaise,
    AttentionClear,
}

#[derive(Debug, Clone)]
pub struct Hook {
    pub key: Option<ProcessKey>,
    pub session: String,
    pub writer: String,
    pub correlation: Option<String>,
    pub action: Action,
    pub user_input: bool,
    pub label: Option<String>,
}
