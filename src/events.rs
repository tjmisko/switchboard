use crate::process::{Process, ProcessKey};

#[derive(Debug, Clone)]
pub struct Event {
    pub at: i64,
    pub kind: EventKind,
}

impl Event {
    pub fn now(kind: EventKind) -> Self {
        Self {
            at: chrono::Utc::now().timestamp_millis(),
            kind,
        }
    }
}

#[derive(Debug, Clone)]
pub enum EventKind {
    ProcessDetect(Process),
    ProcessDeath(ProcessKey),
    ProcessSuspend {
        key: ProcessKey,
        suspended: bool,
    },
    SessionStart {
        key: ProcessKey,
        session: String,
    },
    Hook(Hook),
    Tick,
    CodexTitle(CodexTitle),
    CodexState(crate::codex::recovery::State),
    AttentionAnswered(AttentionAnswered),
    ChildObserved(ChildObservation),
    WorkflowObserved {
        key: ProcessKey,
        run: crate::workflows::Run,
    },
    WorkerObserved {
        child: ChildObservation,
        worker: crate::workflows::Worker,
    },
    Usage(Usage),
    Placement(std::collections::HashMap<crate::location::Location, Place>),
    Named {
        key: ProcessKey,
        name: String,
    },
    HerdrStatus(std::collections::HashMap<crate::location::Location, crate::status::Status>),
    Activity {
        active: bool,
    },
    Focus(Focus),
    Provided(Provided),
}

#[derive(Debug, Clone)]
pub struct Provided {
    pub source: crate::harness::Source,
    pub session: String,
    pub action: Option<Action>,
    pub label: Option<String>,
    pub cwd: Option<std::path::PathBuf>,
    pub claim: Option<(i32, u64)>,
    pub process: Option<Process>,
    pub received: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focus {
    None,
    Local(ProcessKey),
    Remote(crate::federation::RemoteKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Place {
    pub workspace: i64,
    pub x: i64,
    pub y: i64,
    pub tab: u64,
    pub col: u64,
    pub row: u64,
}

#[derive(Debug, Clone)]
pub struct ChildObservation {
    pub key: ProcessKey,
    pub session: String,
    pub id: String,
    pub label: String,
    pub start: i64,
    pub last_activity: i64,
    pub end: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Usage {
    pub at: i64,
    pub key: ProcessKey,
    pub session: String,
    pub message: String,
    pub model: String,
    pub tokens: [u64; 4],
    pub cost_micros: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    SessionStart,
    SessionEnd,
    RunStart,
    RunEnd,
    RunFailed,
    RunLimited,
    AttentionRaise,
    AttentionClear,
    Rescan,
    ToolStart,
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
    pub tool: Option<String>,
    pub hint: bool,
}

#[derive(Debug, Clone)]
pub struct CodexTitle {
    pub key: ProcessKey,
    pub session: String,
    pub pane: String,
    pub blocked: Option<bool>,
}

#[derive(Debug, Clone)]
pub struct AttentionAnswered {
    pub key: ProcessKey,
    pub session: String,
    pub start: i64,
    pub correlation: Option<String>,
}
