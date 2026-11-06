use crate::agents::Agent;
use crate::events::{Action, Event, EventKind};
use crate::process::ProcessKey;
use std::collections::HashMap;

const ACTIVITY_EDGES: usize = 100_000;

#[derive(Default)]
pub struct Switchboard {
    agents: Vec<Agent>,
    index: HashMap<ProcessKey, usize>,
    sessions: HashMap<String, ProcessKey>,
    horizon: i64,
    usage: HashMap<(String, String), (i64, crate::events::Usage)>,
    places: HashMap<i32, crate::events::Place>,
    herdr: HashMap<i32, u8>,
    activity: Vec<(i64, bool)>,
}

impl Switchboard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn apply(&mut self, event: Event) -> bool {
        let affected = match &event.kind {
            EventKind::ProcessDetect(p) => Some(p.process_key()),
            EventKind::ProcessDeath(k) | EventKind::SessionStart { key: k, .. } => Some(*k),
            EventKind::Hook(h) => h.key.or_else(|| self.sessions.get(&h.session).copied()),
            EventKind::Tick => None,
            EventKind::ChildObserved(c) => Some(c.key),
            EventKind::Named { key, .. } => Some(*key),
            EventKind::Usage(_)
            | EventKind::Placement(_)
            | EventKind::HerdrStatus(_)
            | EventKind::Activity { .. } => None,
        };
        let at = event.at;
        let mut changed = self.apply_inner(event);
        if changed && affected.is_some() {
            changed |= self.sync_herdr(affected, at);
        }
        if changed {
            for agent in self
                .agents
                .iter_mut()
                .filter(|a| Some(a.process.process_key()) == affected)
            {
                agent
                    .spans
                    .project(agent.session_started_at, agent.ended_at, self.horizon);
            }
        }
        changed
    }

    fn sync_herdr(&mut self, key: Option<ProcessKey>, at: i64) -> bool {
        let mut changed = false;
        for agent in self
            .agents
            .iter_mut()
            .filter(|a| a.ended_at.is_none() && Some(a.process.process_key()) == key)
        {
            changed |= agent
                .spans
                .set_herdr(self.herdr.get(&agent.process.tty).copied(), at);
        }
        changed
    }

    fn apply_inner(&mut self, event: Event) -> bool {
        match event.kind {
            EventKind::ProcessDetect(process) => {
                if self.index.contains_key(&process.process_key()) {
                    return false;
                }
                self.index.insert(process.process_key(), self.agents.len());
                self.agents.push(Agent::new(process, event.at));
                true
            }
            EventKind::ProcessDeath(key) => {
                let Some(a) = self
                    .agents
                    .iter_mut()
                    .find(|a| a.process.process_key() == key)
                else {
                    return false;
                };
                if a.ended_at.is_some() {
                    return false;
                }
                a.ended_at = Some(event.at.max(a.observed_at));
                a.spans.close(event.at);
                true
            }
            EventKind::SessionStart { key, session } => {
                let Some(target) = self
                    .agents
                    .iter()
                    .find(|a| a.process.process_key() == key && a.ended_at.is_none())
                else {
                    return false;
                };
                if target.session.as_ref() == Some(&session)
                    || (target.session.is_some() && event.at < target.session_bound_at)
                {
                    return false;
                }
                if let Some(other) = self
                    .sessions
                    .get(&session)
                    .copied()
                    .filter(|other| *other != key)
                    && let Some(old) = self
                        .agents
                        .iter_mut()
                        .find(|a| a.process.process_key() == other && a.ended_at.is_none())
                {
                    if event.at < old.session_bound_at {
                        return false;
                    }
                    old.spans.close(event.at);
                    old.spans
                        .project(old.session_started_at, Some(event.at), self.horizon);
                    old.previous
                        .push((session.clone(), std::mem::take(&mut old.spans)));
                    old.session = None;
                    old.session_started_at = event.at;
                    old.session_bound_at = event.at;
                    old.spans.project(event.at, None, self.horizon);
                }
                let Some(a) = self
                    .agents
                    .iter_mut()
                    .find(|a| a.process.process_key() == key && a.ended_at.is_none())
                else {
                    return false;
                };
                if a.session.as_ref() == Some(&session) {
                    return false;
                }
                if a.session.is_some() && event.at < a.session_bound_at {
                    return false;
                }
                if let Some(old) = a.session.take() {
                    if self.sessions.get(&old) == Some(&key) {
                        self.sessions.remove(&old);
                    }
                    a.spans.close(event.at);
                    a.spans
                        .project(a.session_started_at, Some(event.at), self.horizon);
                    a.previous.push((old, std::mem::take(&mut a.spans)));
                    a.session_started_at = event.at;
                }
                self.sessions.insert(session.clone(), key);
                a.session = Some(session);
                a.session_bound_at = event.at;
                true
            }
            EventKind::Hook(hook) => {
                let key = hook
                    .key
                    .filter(|key| {
                        self.agents
                            .iter()
                            .any(|a| a.process.process_key() == *key && a.ended_at.is_none())
                    })
                    .or_else(|| self.sessions.get(&hook.session).copied());
                let Some(key) = key else {
                    return false;
                };
                let Some(agent) = self
                    .agents
                    .iter()
                    .find(|a| a.process.process_key() == key && a.ended_at.is_none())
                else {
                    return false;
                };
                let needs_binding = agent.session.is_none()
                    || (agent.session.as_deref() != Some(&hook.session)
                        && (hook.action == Action::SessionStart
                            || (hook.action == Action::RunStart
                                && hook.writer.is_empty()
                                && event.at > agent.session_bound_at)));
                if !needs_binding && agent.session.as_deref() != Some(&hook.session) {
                    return false;
                }
                if needs_binding && agent.session.is_some() && event.at < agent.session_bound_at {
                    return false;
                }
                let mut changed = false;
                if needs_binding {
                    changed = self.apply(Event {
                        at: event.at,
                        kind: EventKind::SessionStart {
                            key,
                            session: hook.session.clone(),
                        },
                    });
                }
                let agent = self
                    .agents
                    .iter_mut()
                    .find(|a| a.process.process_key() == key)
                    .unwrap();
                if let Some(label) = &hook.label
                    && agent.title != *label
                {
                    agent.title = label.clone();
                    changed = true;
                }
                if hook.action == Action::SessionEnd {
                    agent.spans.close(event.at);
                    return true;
                }
                changed |= agent.spans.heartbeat(&hook.writer, event.at);
                changed | agent.spans.apply(&hook, event.at)
            }
            EventKind::Tick => {
                self.horizon = self.horizon.max(event.at.saturating_sub(120_000));
                let mut changed = false;
                for agent in &mut self.agents {
                    changed |= agent.spans.expire(event.at);
                    agent
                        .spans
                        .project(agent.session_started_at, agent.ended_at, self.horizon);
                }
                changed
            }
            EventKind::ChildObserved(c) => {
                let Some(agent) = self.agents.iter_mut().find(|a| {
                    a.process.process_key() == c.key
                        && a.session.as_deref() == Some(&c.session)
                        && a.ended_at.is_none()
                }) else {
                    return false;
                };
                agent.spans.observe(c)
            }
            EventKind::Named { key, name } => {
                let Some(agent) = self
                    .agents
                    .iter_mut()
                    .find(|a| a.process.process_key() == key && a.ended_at.is_none())
                else {
                    return false;
                };
                if agent.title == name {
                    return false;
                }
                agent.title = name;
                true
            }
            EventKind::Placement(places) => {
                if self.places == places {
                    return false;
                }
                self.places = places;
                true
            }
            EventKind::HerdrStatus(statuses) => {
                self.herdr = statuses;
                let mut changed = false;
                for agent in self.agents.iter_mut().filter(|a| a.ended_at.is_none()) {
                    if agent
                        .spans
                        .set_herdr(self.herdr.get(&agent.process.tty).copied(), event.at)
                    {
                        agent
                            .spans
                            .project(agent.session_started_at, agent.ended_at, self.horizon);
                        changed = true;
                    }
                }
                changed
            }
            EventKind::Activity { active } => {
                if self
                    .activity
                    .last()
                    .is_some_and(|(at, state)| *state == active || event.at < *at)
                {
                    return false;
                }
                if self.activity.len() >= ACTIVITY_EDGES {
                    self.activity.remove(0);
                }
                self.activity.push((event.at, active));
                true
            }
            EventKind::Usage(u) => {
                let id = (u.session.clone(), u.message.clone());
                if self
                    .usage
                    .get(&id)
                    .is_some_and(|(at, old)| *at > event.at || *old == u)
                {
                    return false;
                }
                self.usage.insert(id, (event.at, u));
                true
            }
        }
    }

    pub fn agents(&self) -> std::slice::Iter<'_, Agent> {
        self.agents.iter()
    }

    pub fn usage(&self) -> impl Iterator<Item = &crate::events::Usage> {
        self.usage.values().map(|(_, report)| report)
    }

    pub fn activity(&self) -> &[(i64, bool)] {
        &self.activity
    }

    pub fn place(&self, tty: i32) -> Option<crate::events::Place> {
        self.places.get(&tty).copied()
    }

    pub fn take_closed(&mut self) -> Vec<crate::children::Closed> {
        let mut out = Vec::new();
        for agent in &mut self.agents {
            let current = std::mem::take(&mut agent.spans.closed);
            if let Some(session) = &agent.session {
                out.extend(current.into_iter().map(|c| (session.clone(), c)));
            }
            for (session, spans) in &mut agent.previous {
                let closed = std::mem::take(&mut spans.closed);
                out.extend(closed.into_iter().map(|c| (session.clone(), c)));
            }
        }
        out.into_iter()
            .map(|(session, (id, label, start, end))| crate::children::Closed {
                session,
                id,
                label,
                start,
                end,
            })
            .collect()
    }

    pub fn contains(&self, key: ProcessKey) -> bool {
        self.index.contains_key(&key)
    }
}
