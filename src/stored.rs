//! What a timeline request reads back from history.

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
    #[cfg(feature = "attention")]
    pub operator_since: Option<i64>,
    #[cfg(feature = "attention")]
    pub readers: Vec<(i64, crate::history::Edge)>,
}

#[cfg(feature = "attention")]
#[derive(Debug, Default)]
pub struct LiveTail {
    pub operator: Vec<crate::model::operator::OperatorRow>,
    pub readers: Vec<(i64, crate::history::Edge)>,
}

#[cfg(feature = "attention")]
impl Stored {
    pub fn with_live_operator(mut self, live: Vec<crate::model::operator::OperatorRow>) -> Self {
        for row in live {
            let at = crate::history::operator::anchor(&row);
            self.operator_since = Some(self.operator_since.map_or(at, |since| since.min(at)));
            if !self.operator.contains(&row) {
                self.operator.push(row);
            }
        }
        self
    }

    pub fn with_live_readers(mut self, live: Vec<(i64, crate::history::Edge)>) -> Self {
        for edge in live {
            if !self.readers.contains(&edge) {
                self.readers.push(edge);
            }
        }
        self.readers.sort_by_key(|(at, _)| *at);
        self
    }

    pub fn with_live(self, live: LiveTail) -> Self {
        self.with_live_operator(live.operator)
            .with_live_readers(live.readers)
    }
}
