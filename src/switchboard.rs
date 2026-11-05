use crate::agents::Agent;
use crate::events::{Event, EventKind};
use crate::process::ProcessKey;
use std::collections::HashMap;

#[derive(Default)]
pub struct Switchboard {
    agents: Vec<Agent>,
    sessions: HashMap<String, ProcessKey>,
}

impl Switchboard {
    pub fn new() -> Self { Self::default() }

    pub fn apply(&mut self, event: Event) -> bool {
        match event.kind {
            EventKind::ProcessDetect(process) => {
                if self.agents.iter().any(|a| a.process.process_key() == process.process_key()) { return false; }
                self.agents.push(Agent::new(process, event.at));
                true
            }
            EventKind::ProcessDeath(key) => {
                let Some(a) = self.agents.iter_mut().find(|a| a.process.process_key() == key) else { return false; };
                if a.ended_at.is_some() { return false; }
                a.ended_at = Some(event.at.max(a.observed_at));
                true
            }
            EventKind::SessionStart { key, session } => {
                let Some(a) = self.agents.iter_mut().find(|a| a.process.process_key() == key && a.ended_at.is_none()) else { return false; };
                if a.session.as_ref() == Some(&session) { return false; }
                if let Some(old) = a.session.take() {
                    if self.sessions.get(&old) == Some(&key) { self.sessions.remove(&old); }
                }
                self.sessions.insert(session.clone(), key);
                a.session = Some(session);
                true
            }
        }
    }

    pub fn agents(&self) -> std::slice::Iter<'_, Agent> { self.agents.iter() }
}
