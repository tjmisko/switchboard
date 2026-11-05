use crate::agents::Agent;
use crate::events::{Action, Event, EventKind};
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
                a.spans.close(event.at);
                true
            }
            EventKind::SessionStart { key, session } => {
                let Some(a) = self.agents.iter_mut().find(|a| a.process.process_key() == key && a.ended_at.is_none()) else { return false; };
                if a.session.as_ref() == Some(&session) { return false; }
                if let Some(old) = a.session.take() {
                    if self.sessions.get(&old) == Some(&key) { self.sessions.remove(&old); }
                    a.spans.close(event.at);
                    a.previous.push((old, std::mem::take(&mut a.spans)));
                }
                self.sessions.insert(session.clone(), key);
                a.session = Some(session);
                true
            }
            EventKind::Hook(hook) => {
                let key = hook.key.filter(|key| self.agents.iter().any(|a| a.process.process_key() == *key && a.ended_at.is_none()))
                    .or_else(|| self.sessions.get(&hook.session).copied());
                let Some(key) = key else { return false; };
                let Some(agent) = self.agents.iter().find(|a| a.process.process_key() == key && a.ended_at.is_none()) else { return false; };
                let needs_binding = agent.session.is_none() || (hook.action == Action::SessionStart && agent.session.as_deref() != Some(&hook.session));
                if !needs_binding && agent.session.as_deref() != Some(&hook.session) { return false; }
                let mut changed = false;
                if needs_binding {
                    changed = self.apply(Event { at: event.at, kind: EventKind::SessionStart { key, session: hook.session.clone() } });
                }
                let agent = self.agents.iter_mut().find(|a| a.process.process_key() == key).unwrap();
                if let Some(label) = &hook.label {
                    if agent.title != *label { agent.title = label.clone(); changed = true; }
                }
                if hook.action == Action::SessionEnd {
                    agent.spans.close(event.at);
                    return true;
                }
                changed | agent.spans.apply(&hook, event.at)
            }
            EventKind::Tick => false,
        }
    }

    pub fn agents(&self) -> std::slice::Iter<'_, Agent> { self.agents.iter() }
}
