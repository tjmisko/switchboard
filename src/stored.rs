use crate::{
    children::Closed,
    model::events::Focus,
    settled::{AgentRow, ClosedAttention, ClosedWait, RunRow},
};

#[derive(Debug, Default)]
pub struct Stored {
    pub workflows: Vec<crate::workflows::Run>,
    pub workers: Vec<crate::workflows::Worker>,
    pub agents: Vec<AgentRow>,
    pub runs: Vec<RunRow>,
    pub children: Vec<Closed>,
    pub attention: Vec<ClosedAttention>,
    pub tool_waits: Vec<ClosedWait>,
    pub tool_calls: Vec<crate::model::events::ToolCall>,
    pub activity: Vec<(i64, bool)>,
    pub focus: Vec<(i64, Focus)>,
    #[cfg(feature = "attention")]
    pub operator: Vec<crate::model::operator::OperatorRow>,
    #[cfg(feature = "attention")]
    pub input: Vec<(i64, bool)>,
}

#[cfg(feature = "attention")]
impl Stored {
    pub fn with_live_operator(mut self, live: Vec<crate::model::operator::OperatorRow>) -> Self {
        for row in live {
            if !self.operator.contains(&row) {
                self.operator.push(row);
            }
        }
        self
    }
}
