use crate::{
    children::Closed,
    model::events::Focus,
    settled::{AgentRow, ClosedAttention, RunRow},
};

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
