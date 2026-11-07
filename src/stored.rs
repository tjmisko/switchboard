use crate::{children::Closed, events::Focus, process::ProcessKey};

#[derive(Debug, Clone, PartialEq)]
pub struct AgentRow {
    pub key: ProcessKey,
    pub harness: String,
    pub project: String,
    pub title: String,
    pub session: Option<String>,
    pub observed_at: i64,
    pub ended_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunRow {
    pub key: ProcessKey,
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

#[derive(Debug, Default)]
pub struct Settled {
    pub workflows: Vec<crate::workflows::Run>,
    pub workers: Vec<crate::workflows::Worker>,
    pub agents: Vec<AgentRow>,
    pub runs: Vec<RunRow>,
    pub revised: Vec<(ProcessKey, String, i64)>,
    pub attention: Vec<ClosedAttention>,
    pub activity: Vec<(i64, bool)>,
    pub focus: Vec<(i64, Focus)>,
}

impl Settled {
    pub fn is_empty(&self) -> bool {
        self.agents.is_empty()
            && self.workflows.is_empty()
            && self.workers.is_empty()
            && self.runs.is_empty()
            && self.revised.is_empty()
            && self.attention.is_empty()
            && self.activity.is_empty()
            && self.focus.is_empty()
    }
}

#[derive(Debug, Default)]
pub struct Stored {
    pub workflows: Vec<crate::workflows::Run>,
    pub workers: Vec<crate::workflows::Worker>,
    pub agents: Vec<AgentRow>,
    pub runs: Vec<RunRow>,
    pub children: Vec<Closed>,
    pub attention: Vec<ClosedAttention>,
    pub activity: Vec<(i64, bool)>,
    pub focus: Vec<(i64, Focus)>,
}
