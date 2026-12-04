//! The rows history stores. The board collects them in `Settled` as agents,
//! runs and waits end.

use crate::{model::agents::AgentKey, model::events::Focus};

#[derive(Debug, Clone, PartialEq)]
pub struct AgentRow {
    pub key: AgentKey,
    pub harness: String,
    pub project: String,
    pub title: String,
    pub session: Option<String>,
    pub observed_at: i64,
    pub ended_at: Option<i64>,
    pub cwd: Option<String>,
    pub parent: Option<AgentKey>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SessionRow {
    pub session: String,
    pub harness: String,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub parent_session: Option<String>,
    pub parent_kind: Option<String>,
    pub project: String,
    pub title: String,
    pub seen: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BindingChange {
    Open {
        session: String,
        key: AgentKey,
        start: i64,
        source: &'static str,
    },
    Close {
        session: String,
        key: AgentKey,
        end: i64,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunRow {
    pub key: AgentKey,
    pub session: String,
    pub start: i64,
    pub end: i64,
    pub status: u8,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosedAttention {
    pub session: String,
    pub id: String,
    pub start: i64,
    pub end: i64,
    pub user_input: bool,
    pub placeholder: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClosedWait {
    pub session: String,
    pub writer: String,
    pub start: i64,
    pub end: i64,
}

#[derive(Debug, Default)]
pub struct Settled {
    pub workflows: Vec<crate::model::workflows::Run>,
    pub workers: Vec<crate::model::workflows::Worker>,
    pub agents: Vec<AgentRow>,
    pub sessions: Vec<SessionRow>,
    pub bindings: Vec<BindingChange>,
    pub runs: Vec<RunRow>,
    pub revised: Vec<(AgentKey, String, i64)>,
    pub attention: Vec<ClosedAttention>,
    pub tool_waits: Vec<ClosedWait>,
    pub activity: Vec<(i64, bool)>,
    pub focus: Vec<(i64, Focus)>,
    #[cfg(feature = "attention")]
    pub attention_edges: Vec<(i64, crate::history::Edge)>,
    #[cfg(feature = "attention")]
    pub operator: Vec<crate::model::operator::OperatorRow>,
}

impl Settled {
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty()
            && self.sessions.is_empty()
            && self.bindings.is_empty()
            && self.workflows.is_empty()
            && self.workers.is_empty()
            && self.runs.is_empty()
            && self.revised.is_empty()
            && self.attention.is_empty()
            && self.tool_waits.is_empty()
            && self.activity.is_empty()
            && self.focus.is_empty()
            && self.attention_edges_empty()
            && self.operator_empty()
    }

    fn operator_empty(&self) -> bool {
        #[cfg(feature = "attention")]
        return self.operator.is_empty();
        #[cfg(not(feature = "attention"))]
        true
    }

    fn attention_edges_empty(&self) -> bool {
        #[cfg(feature = "attention")]
        return self.attention_edges.is_empty();
        #[cfg(not(feature = "attention"))]
        true
    }
}
