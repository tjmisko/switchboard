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
}
