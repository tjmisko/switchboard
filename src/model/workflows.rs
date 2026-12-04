//! Claude workflow runs and their workers.

use crate::{
    model::events::ChildObservation,
    transcript::{epoch, safe_id},
};
use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub session: String,
    pub id: String,
    pub label: String,
    pub start: i64,
    pub last_activity: i64,
    pub end: Option<i64>,
    pub status: String,
    pub updated_at: i64,
}

impl Run {
    pub fn legacy(c: &ChildObservation) -> Self {
        Self {
            session: c.session.clone(),
            id: c.id.clone(),
            label: c.label.clone(),
            start: c.start,
            last_activity: c.last_activity,
            end: c.end,
            updated_at: c.last_activity,
            status: if c.end.is_some() { "ended" } else { "running" }.into(),
        }
    }

    pub fn merge(&mut self, mut next: Self) -> bool {
        if next.updated_at < self.updated_at
            || (next.updated_at == self.updated_at && next.last_activity < self.last_activity)
            || (next.status == "unknown" && self.end.is_none())
            || (next.last_activity == self.last_activity
                && self.end.is_some()
                && !matches!(self.status.as_str(), "running" | "unknown" | "stalled")
                && next.end.is_none())
        {
            if next.start < self.start {
                self.start = next.start;
                return true;
            }
            return false;
        }
        next.start = next.start.min(self.start);
        if next.label.is_empty() || next.label == "workflow" {
            next.label = self.label.clone();
        }
        if *self == next {
            return false;
        }
        *self = next;
        true
    }

    pub fn json(&self) -> Value {
        json!({"session": self.session, "id": self.id, "name": self.label,
            "start": self.start, "last_activity": self.last_activity, "end": self.end, "status": self.status,
            "updated_at": self.updated_at})
    }

    pub fn parse(v: &Value) -> Option<Self> {
        let start = epoch(&v["start"])?;
        let last_activity = epoch(&v["last_activity"])?;
        let end = if v["end"].is_null() {
            None
        } else {
            Some(epoch(&v["end"])?)
        };
        let session = v["session"].as_str()?.to_owned();
        let id = v["id"].as_str()?.to_owned();
        let label = v["name"].as_str()?.to_owned();
        let status = v["status"].as_str()?.to_owned();
        let updated_at = v["updated_at"].as_i64().unwrap_or(0);
        if !safe_id(&session)
            || !safe_id(&id)
            || !id.starts_with("wf_")
            || label.len() > 512
            || start < 0
            || updated_at < 0
            || last_activity < start
            || end.is_some_and(|e| e < start)
            || !matches!(
                status.as_str(),
                "running"
                    | "completed"
                    | "failed"
                    | "killed"
                    | "unknown"
                    | "stalled"
                    | "interrupted"
                    | "ended"
            )
        {
            return None;
        }
        Some(Self {
            session,
            id,
            label,
            start,
            last_activity,
            end,
            status,
            updated_at,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Worker {
    pub session: String,
    pub id: String,
    pub workflow: String,
    pub description: String,
    pub phase: String,
}

impl Worker {
    pub fn json(&self) -> Value {
        json!({"session": self.session, "id": self.id, "workflow_id": self.workflow,
            "description": self.description, "phase": self.phase})
    }

    pub fn parse(v: &Value) -> Option<Self> {
        let worker = Self {
            session: v["session"].as_str()?.into(),
            id: v["id"].as_str()?.into(),
            workflow: v["workflow_id"].as_str()?.into(),
            description: v["description"].as_str()?.into(),
            phase: v["phase"].as_str()?.into(),
        };
        (safe_id(&worker.session)
            && safe_id(&worker.id)
            && safe_id(&worker.workflow)
            && worker.workflow.starts_with("wf_")
            && worker.description.len() <= 512
            && worker.phase.len() <= 128)
            .then_some(worker)
    }
}
