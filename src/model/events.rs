//! Events flowing to the board.

use crate::model::agents::AgentKey;
use crate::model::tasks::{EndReason, ProcessOrigin, Role, ServiceState, TaskId, TaskKind};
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
    ReportedDetect {
        source: crate::harness::Source,
        serial: u64,
        cwd: Option<std::path::PathBuf>,
    },
    ProcessDeath(ProcessKey),
    ReportedEnd {
        serial: u64,
    },
    ProcessSuspend {
        key: ProcessKey,
        suspended: bool,
    },
    SessionStart {
        key: AgentKey,
        session: String,
    },
    Hook(Hook),
    Tick,
    BlockSighting(BlockSighting),
    SessionSnapshot(Snapshot),
    AttentionAnswered(AttentionAnswered),
    ChildObserved(ChildObservation),
    ToolWaitObserved(ToolWait),
    ToolCallObserved(ToolCall),
    WorkflowObserved {
        key: AgentKey,
        run: crate::model::workflows::Run,
    },
    WorkerObserved {
        child: ChildObservation,
        worker: crate::model::workflows::Worker,
    },
    Usage(Usage),
    Placement(std::collections::HashMap<crate::model::location::Location, Place>),
    Named {
        key: AgentKey,
        name: String,
    },
    StatusClaims(StatusClaims),
    Activity {
        active: bool,
    },
    Focus(Focus),
    Provided(Provided),
    TaskStarted(TaskDeclared),
    TaskEnded {
        key: Option<AgentKey>,
        session: String,
        id: TaskId,
        reason: EndReason,
    },
    TaskSnapshot {
        key: Option<AgentKey>,
        session: String,
        tasks: Vec<TaskDeclared>,
    },
    ProcessTreeObserved(TreeDiff),
    SourceTasks {
        source: String,
        tasks: Vec<SourceTask>,
    },
    #[cfg(feature = "attention")]
    Window(WindowContext),
    #[cfg(feature = "attention")]
    Input {
        active: bool,
    },
    #[cfg(feature = "attention")]
    ReaderAttach {
        pid: i32,
        starttime: u64,
        window: u32,
        resource: String,
        title: String,
        agent: Option<String>,
        session: Option<String>,
    },
    #[cfg(feature = "attention")]
    ReaderDetach {
        pid: i32,
    },
}

#[cfg(feature = "attention")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowContext {
    pub app: String,
    pub pid: i32,
    pub project: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskDeclared {
    pub key: Option<AgentKey>,
    pub session: String,
    pub id: TaskId,
    pub kind: TaskKind,
    pub command: Option<String>,
    pub role: Option<Role>,
    pub start: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SourceTask {
    pub id: String,
    pub name: String,
    pub session: Option<String>,
    pub agent_pid: Option<i32>,
    pub role: Role,
    pub command: Option<String>,
    pub start: i64,
    pub port: Option<u16>,
    pub state: ServiceState,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TreeDiff {
    pub harness: ProcessKey,
    pub full: bool,
    pub more: bool,
    pub started: Vec<Descendant>,
    pub ended: Vec<ProcessKey>,
    pub listening: Vec<ProcessKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Descendant {
    pub key: ProcessKey,
    pub ppid: i32,
    pub start: i64,
    pub command: Option<String>,
    pub origin: ProcessOrigin,
    pub listening: bool,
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
    pub provider: Option<String>,
    pub model: Option<String>,
    pub parent: Option<String>,
    pub received: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Focus {
    None,
    Local(AgentKey),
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ChildKind {
    #[default]
    Plain,
    Workflow,
}

impl ChildKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Workflow => "workflow",
        }
    }

    pub fn parse(text: &str) -> Self {
        match text {
            "workflow" => Self::Workflow,
            _ => Self::Plain,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ChildObservation {
    pub key: AgentKey,
    pub session: String,
    pub id: String,
    pub label: String,
    pub start: i64,
    pub last_activity: i64,
    pub end: Option<i64>,
    pub blocking: bool,
    pub in_flight: bool,
    pub kind: ChildKind,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolWait {
    pub key: AgentKey,
    pub session: String,
    pub writer: String,
    pub start: i64,
    pub end: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub session: String,
    pub writer: String,
    pub id: String,
    pub start: i64,
    pub end: i64,
    pub command: String,
    pub description: String,
    pub category: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Usage {
    pub at: i64,
    pub key: AgentKey,
    pub session: String,
    pub message: String,
    pub child: Option<String>,
    pub model: String,
    pub provider: Option<String>,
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
    pub key: Option<AgentKey>,
    pub session: String,
    pub writer: String,
    pub correlation: Option<String>,
    pub action: Action,
    pub user_input: bool,
    pub label: Option<String>,
    pub tool: Option<String>,
    pub hint: bool,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub agent_type: Option<String>,
}

/// Outside observer saw a session blocked or not blocked.
#[derive(Debug, Clone)]
pub struct BlockSighting {
    pub key: AgentKey,
    pub session: String,
    pub pane: String,
    pub blocked: Option<bool>,
}

/// Outside source reports each location's status is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusClaims {
    pub source: &'static str,
    pub claims:
        std::collections::HashMap<crate::model::location::Location, crate::model::status::Status>,
}

/// Session snapshot: the harness's own server says an agent runs a session with a status.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub key: AgentKey,
    pub session: String,
    pub previous: Option<String>,
    pub since: i64,
    pub status: crate::model::status::Status,
    pub user_input: bool,
}

#[derive(Debug, Clone)]
pub struct AttentionAnswered {
    pub key: AgentKey,
    pub session: String,
    pub start: i64,
    pub correlation: Option<String>,
}
