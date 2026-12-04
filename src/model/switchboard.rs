//! In-memory agent store.

use crate::model::agents::Agent;
use crate::model::agents::AgentKey;
use crate::model::events::{Action, Event, EventKind};
use crate::model::location::Location;
use crate::model::status::Status;
use crate::settled::{AgentRow, BindingChange, ClosedAttention, RunRow, SessionRow, Settled};
use std::collections::{HashMap, HashSet, VecDeque};

const MAX_UNBOUND: usize = 4096;

/// Evidence: where a session binding came from, with what that source must satisfy.
pub(crate) enum Evidence<'a> {
    Link,
    Hook(&'a crate::model::events::Hook),
    Snapshot {
        state: &'a crate::model::events::Snapshot,
        now: i64,
    },
}

pub(crate) enum Bound {
    Refused,
    Unchanged,
    Changed,
}

/// Sighting: what the store remembers of the last blocked sighting for one agent.
#[derive(Default)]
pub(crate) struct Sighting {
    pub session: String,
    pub pane: String,
    pub at: i64,
    pub requests: Vec<(i64, Option<String>)>,
}

/// Unbound hooks: hooks that arrived before their session was bound to an agent.
#[derive(Default)]
pub struct UnboundHooks(VecDeque<Event>);

impl UnboundHooks {
    pub fn push(&mut self, event: Event) {
        if self.0.len() == MAX_UNBOUND {
            self.0.pop_front();
        }
        self.0.push_back(event);
    }

    pub fn take(&mut self, session: &str, since: i64) -> Vec<Event> {
        let mut out = Vec::new();
        self.0.retain(|event| {
            if matches!(&event.kind, EventKind::Hook(h) if h.session == session) {
                if event.at >= since {
                    out.push(event.clone());
                }
                false
            } else {
                true
            }
        });
        out
    }
}

#[derive(Default)]
pub struct Switchboard {
    agents: Vec<Agent>,
    index: HashMap<AgentKey, usize>,
    sessions: HashMap<String, AgentKey>,
    horizon: i64,
    places: HashMap<Location, crate::model::events::Place>,
    claims: HashMap<Location, Status>,
    claim_source: &'static str,
    dirty: HashSet<AgentKey>,
    deferred: bool,
    sightings: HashMap<AgentKey, Sighting>,
    unbound: UnboundHooks,
    last_hooks: HashMap<AgentKey, i64>,
    bindings: Vec<BindingChange>,
    parents: HashMap<String, String>,
    seen: HashMap<AgentKey, i64>,
    #[cfg(feature = "attention")]
    pub operator: crate::model::operator::Operator,
    classifier: std::sync::Arc<crate::model::tasks::Classifier>,
}

impl Switchboard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_classifier(classifier: crate::model::tasks::Classifier) -> Self {
        Self {
            classifier: classifier.into(),
            ..Self::default()
        }
    }

    pub fn apply(&mut self, event: Event) -> bool {
        let affected = match &event.kind {
            EventKind::ProcessDetect(p) => Some(AgentKey::Process(p.process_key())),
            EventKind::ReportedDetect { serial, .. } | EventKind::ReportedEnd { serial } => {
                Some(AgentKey::Reported { serial: *serial })
            }
            EventKind::ProcessDeath(k) | EventKind::ProcessSuspend { key: k, .. } => {
                Some(AgentKey::Process(*k))
            }
            EventKind::SessionStart { key: k, .. } => Some(*k),
            EventKind::Hook(h) => h.key.or_else(|| self.sessions.get(&h.session).copied()),
            EventKind::TaskStarted(crate::model::events::TaskDeclared { key, session, .. })
            | EventKind::TaskEnded { key, session, .. }
            | EventKind::TaskSnapshot { key, session, .. } => {
                key.or_else(|| self.sessions.get(session).copied())
            }
            EventKind::ProcessTreeObserved(diff) => Some(AgentKey::Process(diff.harness)),
            EventKind::AttentionAnswered(a) => Some(a.key),
            EventKind::BlockSighting(t) => Some(t.key),
            EventKind::SessionSnapshot(s) => Some(s.key),
            EventKind::Tick => None,
            EventKind::ChildObserved(c) => Some(c.key),
            EventKind::ToolWaitObserved(w) => Some(w.key),
            EventKind::WorkflowObserved { key, .. } => Some(*key),
            EventKind::WorkerObserved { child, .. } => Some(child.key),
            EventKind::Named { key, .. } => Some(*key),
            EventKind::Usage(_)
            | EventKind::ToolCallObserved(_)
            | EventKind::Placement(_)
            | EventKind::StatusClaims(_)
            | EventKind::Activity { .. }
            | EventKind::Focus(_)
            | EventKind::SourceTasks { .. }
            | EventKind::Provided(_) => None,
            #[cfg(feature = "attention")]
            EventKind::Window(_)
            | EventKind::Input { .. }
            | EventKind::ReaderAttach { .. }
            | EventKind::ReaderDetach { .. } => None,
        };
        let at = event.at;
        let mut changed = self.apply_inner(event);
        if let Some(key) = affected.filter(|_| changed) {
            self.dirty.insert(key);
            let seen = self.seen.entry(key).or_insert(at);
            *seen = (*seen).max(at);
        }
        if changed && affected.is_some() {
            changed |= self.sync_claims(affected, at);
        }
        if changed && !self.deferred {
            for agent in self.agents.iter_mut().filter(|a| Some(a.key()) == affected) {
                agent
                    .spans
                    .project(agent.session_started_at, agent.ended_at, self.horizon);
            }
        }
        changed
    }

    fn sync_claims(&mut self, key: Option<AgentKey>, at: i64) -> bool {
        let mut changed = false;
        for agent in self
            .agents
            .iter_mut()
            .filter(|a| a.ended_at.is_none() && Some(a.key()) == key)
        {
            changed |= agent.spans.set_claim(
                self.claim_source,
                agent.location.and_then(|l| self.claims.get(&l).copied()),
                at,
            );
        }
        changed
    }

    fn detect(&mut self, mut agent: Agent) -> bool {
        let key = agent.key();
        if self.index.contains_key(&key) {
            return false;
        }
        agent.spans.classifier = self.classifier.clone();
        self.index.insert(key, self.agents.len());
        self.agents.push(agent);
        true
    }

    fn end(&mut self, key: AgentKey, at: i64) -> bool {
        self.sightings.remove(&key);
        let Some(a) = self.agents.iter_mut().find(|a| a.key() == key) else {
            return false;
        };
        if a.ended_at.is_some() {
            return false;
        }
        let end = at.max(a.observed_at);
        a.ended_at = Some(end);
        a.spans.close(at);
        if let (Some(session), Some(_)) = (a.session.clone(), key.process()) {
            self.bindings
                .push(BindingChange::Close { session, key, end });
        }
        true
    }

    fn apply_inner(&mut self, event: Event) -> bool {
        match event.kind {
            EventKind::ProcessDetect(process) => self.detect(Agent::new(process, event.at)),
            EventKind::ReportedDetect {
                source,
                serial,
                cwd,
            } => self.detect(Agent::reported(source, serial, cwd, event.at)),
            EventKind::ProcessDeath(key) => self.end(AgentKey::Process(key), event.at),
            EventKind::ReportedEnd { serial } => self.end(AgentKey::Reported { serial }, event.at),
            EventKind::ProcessSuspend { key, suspended } => {
                let key = AgentKey::Process(key);
                if suspended {
                    self.sightings.remove(&key);
                }
                let Some(a) = self
                    .agents
                    .iter_mut()
                    .find(|a| a.key() == key && a.ended_at.is_none())
                else {
                    return false;
                };
                a.spans.set_suspended(suspended, event.at)
            }
            EventKind::SessionStart { key, session } => {
                matches!(
                    self.bind(key, &session, event.at, Evidence::Link),
                    Bound::Changed
                )
            }
            EventKind::Hook(hook) => {
                let key = hook
                    .key
                    .filter(|key| {
                        self.agents
                            .iter()
                            .any(|a| a.key() == *key && a.ended_at.is_none())
                    })
                    .or_else(|| self.sessions.get(&hook.session).copied());
                let Some(key) = key else {
                    self.unbound.push(Event {
                        at: event.at,
                        kind: EventKind::Hook(hook),
                    });
                    return false;
                };
                let mut changed =
                    match self.bind(key, &hook.session, event.at, Evidence::Hook(&hook)) {
                        Bound::Refused => return false,
                        Bound::Unchanged => false,
                        Bound::Changed => self.settle_binding(key, event.at),
                    };
                let agent = self.agents.iter_mut().find(|a| a.key() == key).unwrap();
                if let Some(label) = &hook.label
                    && agent.title != *label
                {
                    agent.title = label.clone();
                    changed = true;
                }
                if let Some(provider) = hook.provider.as_deref().filter(|p| !p.is_empty())
                    && agent.provider.as_deref() != Some(provider)
                {
                    agent.provider = Some(provider.to_owned());
                    changed = true;
                }
                if let Some(model) = hook.model.as_deref().filter(|m| !m.is_empty())
                    && (hook.action == Action::SessionStart || !agent.model_from_usage)
                {
                    if hook.action == Action::SessionStart {
                        agent.model_from_usage = false;
                    }
                    if agent.model.as_deref() != Some(model) {
                        agent.model = Some(model.to_owned());
                        changed = true;
                    }
                }
                if hook.action == Action::SessionEnd {
                    self.sightings.remove(&key);
                    agent.spans.close_session(event.at);
                    return true;
                }
                changed |= agent.spans.heartbeat(&hook.writer, event.at);
                changed | agent.spans.apply(&hook, event.at)
            }
            EventKind::BlockSighting(sighting) => {
                let answers = self.sighting_answers(&sighting, event.at);
                let mut changed = false;
                for answer in answers {
                    changed |= self.apply(answer);
                }
                changed
            }
            EventKind::SessionSnapshot(state) => self.restore_snapshot(state, event.at),
            EventKind::AttentionAnswered(answer) => {
                let Some(agent) = self.agents.iter_mut().find(|a| {
                    a.key() == answer.key
                        && a.session.as_deref() == Some(&answer.session)
                        && a.ended_at.is_none()
                }) else {
                    return false;
                };
                agent.spans.answer(&answer, event.at)
            }
            EventKind::Tick => {
                self.horizon = self.horizon.max(event.at.saturating_sub(120_000));
                let mut changed = false;
                for agent in &mut self.agents {
                    let before = agent.spans.status_underlying();
                    changed |= agent.spans.expire(event.at);
                    agent.spans.tasks.expire(event.at);
                    changed |= before != agent.spans.status_underlying();
                    if self.deferred {
                        continue;
                    }
                    agent
                        .spans
                        .project(agent.session_started_at, agent.ended_at, self.horizon);
                }
                changed
            }
            EventKind::ChildObserved(c) => {
                let Some(agent) = self.agents.iter_mut().find(|a| {
                    a.key() == c.key
                        && a.session.as_deref() == Some(&c.session)
                        && a.ended_at.is_none()
                }) else {
                    return false;
                };
                if c.id.starts_with("wf_") {
                    let mut run = crate::model::workflows::Run::legacy(&c);
                    run.updated_at = event.at;
                    agent.spans.observe_workflow(run)
                } else {
                    agent.spans.observe(c)
                }
            }
            EventKind::ToolWaitObserved(w) => {
                let Some(agent) = self.agents.iter_mut().find(|a| {
                    a.key() == w.key
                        && a.session.as_deref() == Some(&w.session)
                        && a.ended_at.is_none()
                }) else {
                    return false;
                };
                agent.spans.observe_wait(&w.writer, w.start, w.end)
            }
            EventKind::WorkflowObserved { key, mut run } => {
                let Some(agent) = self.agents.iter_mut().find(|a| {
                    a.key() == key
                        && a.session.as_deref() == Some(&run.session)
                        && a.ended_at.is_none()
                }) else {
                    return false;
                };
                run.updated_at = event.at;
                agent.spans.observe_workflow(run)
            }
            EventKind::WorkerObserved { child, worker } => {
                let Some(agent) = self.agents.iter_mut().find(|a| {
                    a.key() == child.key
                        && a.session.as_deref() == Some(&child.session)
                        && a.ended_at.is_none()
                }) else {
                    return false;
                };
                let changed = agent.spans.observe_worker(worker);
                agent.spans.observe(child) || changed
            }
            EventKind::Named { key, name } => {
                let Some(agent) = self
                    .agents
                    .iter_mut()
                    .find(|a| a.key() == key && a.ended_at.is_none())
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
            EventKind::StatusClaims(claims) => {
                self.claim_source = claims.source;
                self.claims = claims.claims;
                let mut changed = false;
                for agent in self.agents.iter_mut().filter(|a| a.ended_at.is_none()) {
                    if agent.spans.set_claim(
                        self.claim_source,
                        agent.location.and_then(|l| self.claims.get(&l).copied()),
                        event.at,
                    ) {
                        agent
                            .spans
                            .project(agent.session_started_at, agent.ended_at, self.horizon);
                        changed = true;
                    }
                }
                changed
            }
            EventKind::TaskStarted(declared) => {
                let Some(agent) = self.task_agent(declared.key, &declared.session) else {
                    return false;
                };
                let before = agent.spans.status_underlying();
                agent.spans.tasks.declared(&declared);
                before != agent.spans.status_underlying()
            }
            EventKind::TaskEnded {
                key,
                session,
                id,
                reason,
            } => {
                let Some(agent) = self.task_agent(key, &session) else {
                    return false;
                };
                let before = agent.spans.status_underlying();
                agent.spans.tasks.ended(&id, reason, event.at);
                before != agent.spans.status_underlying()
            }
            EventKind::TaskSnapshot {
                key,
                session,
                tasks,
            } => {
                let Some(agent) = self.task_agent(key, &session) else {
                    return false;
                };
                let before = agent.spans.status_underlying();
                agent.spans.tasks.snapshot(&tasks, event.at);
                before != agent.spans.status_underlying()
            }
            EventKind::SourceTasks {
                source,
                tasks: listed,
            } => {
                let mut changed = false;
                for agent in self.agents.iter_mut().filter(|a| a.ended_at.is_none()) {
                    let pid = agent.process().map(|process| process.pid);
                    let mine: Vec<_> = listed
                        .iter()
                        .filter(|task| match &task.session {
                            Some(session) => agent.session.as_ref() == Some(session),
                            None => task.agent_pid.is_some() && task.agent_pid == pid,
                        })
                        .cloned()
                        .collect();
                    let before = (agent.spans.status_underlying(), agent.spans.services());
                    agent.spans.tasks.source(&source, &mine, event.at);
                    if before == (agent.spans.status_underlying(), agent.spans.services()) {
                        continue;
                    }
                    agent
                        .spans
                        .project(agent.session_started_at, agent.ended_at, self.horizon);
                    self.dirty.insert(agent.key());
                    changed = true;
                }
                changed
            }
            EventKind::ProcessTreeObserved(diff) => {
                let key = AgentKey::Process(diff.harness);
                let Some(agent) = self
                    .agents
                    .iter_mut()
                    .find(|a| a.key() == key && a.ended_at.is_none())
                else {
                    return false;
                };
                let before = agent.spans.status_underlying();
                agent.spans.tasks.observed(&diff, event.at);
                before != agent.spans.status_underlying()
            }
            EventKind::Usage(usage) => {
                let Some(agent) = self.agents.iter_mut().find(|a| {
                    a.key() == usage.key
                        && a.session.as_deref() == Some(&usage.session)
                        && a.ended_at.is_none()
                }) else {
                    return false;
                };
                let mut changed = false;
                if !usage.model.is_empty() && !from_subagent(agent.harness, &usage.message) {
                    agent.model_from_usage = true;
                    if agent.model.as_deref() != Some(&usage.model) {
                        agent.model = Some(usage.model);
                        changed = true;
                    }
                }
                if let Some(provider) = usage.provider.filter(|p| !p.is_empty())
                    && agent.provider.as_deref() != Some(&provider)
                    && (agent.provider.is_none() || !from_subagent(agent.harness, &usage.message))
                {
                    agent.provider = Some(provider);
                    changed = true;
                }
                if changed {
                    self.dirty.insert(agent.key());
                }
                changed
            }
            EventKind::ToolCallObserved(_)
            | EventKind::Provided(_)
            | EventKind::Activity { .. }
            | EventKind::Focus(_) => false,
            #[cfg(feature = "attention")]
            EventKind::Window(_)
            | EventKind::Input { .. }
            | EventKind::ReaderAttach { .. }
            | EventKind::ReaderDetach { .. } => false,
        }
    }

    fn task_agent(&mut self, key: Option<AgentKey>, session: &str) -> Option<&mut Agent> {
        let key = key
            .filter(|key| {
                self.agents
                    .iter()
                    .any(|a| a.key() == *key && a.ended_at.is_none())
            })
            .or_else(|| self.sessions.get(session).copied())?;
        self.agents.iter_mut().find(|a| {
            a.key() == key && a.ended_at.is_none() && a.session.as_deref() == Some(session)
        })
    }

    pub fn agents(&self) -> std::slice::Iter<'_, Agent> {
        self.agents.iter()
    }

    pub fn place(&self, location: Location) -> Option<crate::model::events::Place> {
        self.places.get(&location).copied()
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
            .map(
                |(session, (id, label, start, end))| crate::children::Closed {
                    session,
                    suspect: false,
                    id,
                    label,
                    start,
                    end,
                },
            )
            .collect()
    }

    pub fn take_settled(&mut self) -> Settled {
        let mut out = Settled::default();
        for agent in &mut self.agents {
            let key = agent.key();
            let before = out.runs.len() + out.revised.len();
            for (session, spans) in &mut agent.previous {
                drain_runs(&mut out, key, session, spans, true);
            }
            let ended = agent.ended_at.is_some();
            if ended || agent.session.is_some() {
                let session = agent.session.clone().unwrap_or_default();
                drain_runs(&mut out, key, &session, &mut agent.spans, ended);
            }
            if out.runs.len() + out.revised.len() != before {
                self.dirty.insert(key);
            }
            for (session, spans) in &mut agent.previous {
                drain_attention(&mut out.attention, session, spans);
                drain_waits(&mut out.tool_waits, session, spans);
                out.workflows.append(&mut spans.workflow_updates);
                out.workers.append(&mut spans.worker_updates);
            }
            if let Some(session) = &agent.session {
                drain_attention(&mut out.attention, session, &mut agent.spans);
                drain_waits(&mut out.tool_waits, session, &mut agent.spans);
                out.workflows.append(&mut agent.spans.workflow_updates);
                out.workers.append(&mut agent.spans.worker_updates);
            }
        }
        for key in std::mem::take(&mut self.dirty) {
            let Some(agent) = self.index.get(&key).map(|i| &self.agents[*i]) else {
                continue;
            };
            out.agents.push(AgentRow {
                key,
                harness: agent.harness.name().into(),
                project: agent.project.clone(),
                title: agent.title.clone(),
                session: agent.session.clone(),
                observed_at: agent.observed_at,
                ended_at: agent.ended_at,
                cwd: agent.cwd.as_ref().map(|p| p.to_string_lossy().into_owned()),
                parent: agent.parent.map(AgentKey::Process),
            });
            let seen = agent
                .ended_at
                .or_else(|| self.seen.get(&key).copied())
                .unwrap_or(agent.observed_at)
                .max(agent.observed_at);
            for (session, spans) in &agent.previous {
                let ended = spans.runs_sent.iter().filter_map(|run| run.end).max();
                out.sessions.push(self.session_row(
                    agent,
                    session,
                    true,
                    ended.unwrap_or(agent.observed_at),
                ));
            }
            if let Some(session) = &agent.session {
                out.sessions
                    .push(self.session_row(agent, session, false, seen));
            }
        }
        out.bindings = std::mem::take(&mut self.bindings);
        out
    }

    fn session_row(&self, agent: &Agent, session: &str, previous: bool, seen: i64) -> SessionRow {
        let parent_session = self.parents.get(session).cloned();
        SessionRow {
            session: session.into(),
            harness: agent.harness.name().into(),
            provider: agent.provider.clone().filter(|_| !previous),
            model: agent.model.clone().filter(|_| !previous),
            parent_kind: parent_session.as_ref().map(|_| "nested".into()),
            parent_session,
            project: if previous {
                String::new()
            } else {
                agent.project.clone()
            },
            title: if previous {
                String::new()
            } else {
                agent.title.clone()
            },
            seen,
        }
    }

    pub fn holder(&self, session: &str) -> Option<AgentKey> {
        self.sessions.get(session).copied().filter(|key| {
            self.index
                .get(key)
                .is_some_and(|i| self.agents[*i].ended_at.is_none())
        })
    }

    fn bind(&mut self, key: AgentKey, session: &str, at: i64, evidence: Evidence) -> Bound {
        let source = match &evidence {
            Evidence::Hook(_) => "hook",
            Evidence::Snapshot { .. } => "codex_recovery",
            Evidence::Link => {
                let external = self.index.get(&key).is_some_and(|i| {
                    matches!(
                        self.agents[*i].harness,
                        crate::harness::Harness::External(_)
                    )
                });
                if external {
                    "report_claim"
                } else {
                    "session_file"
                }
            }
        };
        let binds = match evidence {
            Evidence::Link => true,
            Evidence::Hook(hook) => match self.hook_binds(key, hook, at) {
                Some(binds) => binds,
                None => return Bound::Refused,
            },
            Evidence::Snapshot { state, now } => {
                if !self.snapshot_binds(state, now) {
                    return Bound::Refused;
                }
                true
            }
        };
        if matches!(evidence, Evidence::Hook(_)) {
            self.last_hooks
                .entry(key)
                .and_modify(|last| *last = (*last).max(at))
                .or_insert(at);
        }
        if !binds {
            return Bound::Unchanged;
        }
        if !self.rebind(key, session, at, source) {
            return Bound::Unchanged;
        }
        self.dirty.insert(key);
        Bound::Changed
    }

    fn settle_binding(&mut self, key: AgentKey, at: i64) -> bool {
        self.sync_claims(Some(key), at);
        if !self.deferred {
            for agent in self.agents.iter_mut().filter(|a| a.key() == key) {
                agent
                    .spans
                    .project(agent.session_started_at, agent.ended_at, self.horizon);
            }
        }
        true
    }

    fn hook_binds(
        &self,
        key: AgentKey,
        hook: &crate::model::events::Hook,
        at: i64,
    ) -> Option<bool> {
        let agent = self
            .agents
            .iter()
            .find(|a| a.key() == key && a.ended_at.is_none())?;
        let needs_binding = agent.session.is_none()
            || (agent.session.as_deref() != Some(&hook.session)
                && (hook.action == Action::SessionStart
                    || (hook.action == Action::RunStart
                        && hook.writer.is_empty()
                        && at > agent.session_bound_at)));
        if !agent.harness.rules().binds_on_closing_hook
            && needs_binding
            && matches!(
                hook.action,
                Action::SessionEnd
                    | Action::RunEnd
                    | Action::RunFailed
                    | Action::RunLimited
                    | Action::AttentionClear
            )
        {
            return None;
        }
        if !needs_binding && agent.session.as_deref() != Some(&hook.session) {
            return None;
        }
        if needs_binding && agent.session.is_some() && at < agent.session_bound_at {
            return None;
        }
        Some(needs_binding)
    }

    fn snapshot_binds(&self, state: &crate::model::events::Snapshot, at: i64) -> bool {
        let Some(agent) = self
            .agents
            .iter()
            .find(|a| a.key() == state.key && a.ended_at.is_none())
        else {
            return false;
        };
        if agent.session != state.previous
            || state.since < agent.observed_at
            || state.since > at
            || agent.session_bound_at > state.since
            || !matches!(
                state.status,
                Status::Working | Status::Idle | Status::Permission
            )
            || (agent.session.as_ref() != Some(&state.session)
                && self
                    .last_hooks
                    .get(&state.key)
                    .is_some_and(|last| *last > state.since))
        {
            return false;
        }
        if let Some(other) = self.holder(&state.session).filter(|key| *key != state.key)
            && (self.agents[self.index[&other]].session_bound_at > state.since
                || self
                    .last_hooks
                    .get(&other)
                    .is_some_and(|last| *last > state.since))
        {
            return false;
        }
        true
    }

    fn rebind(&mut self, key: AgentKey, session: &str, at: i64, source: &'static str) -> bool {
        let Some(target) = self
            .agents
            .iter()
            .find(|a| a.key() == key && a.ended_at.is_none())
        else {
            return false;
        };
        if target.session.as_deref() == Some(session)
            || (target.session.is_some() && at < target.session_bound_at)
        {
            return false;
        }
        if let Some(other) = self
            .sessions
            .get(session)
            .copied()
            .filter(|other| *other != key)
            && let Some(old) = self
                .agents
                .iter_mut()
                .find(|a| a.key() == other && a.ended_at.is_none())
        {
            if at < old.session_bound_at {
                return false;
            }
            self.dirty.insert(other);
            if other.process().is_some() {
                self.bindings.push(BindingChange::Close {
                    session: session.to_string(),
                    key: other,
                    end: at,
                });
            }
            let mut archived = old.spans.rotate(at);
            archived.project(old.session_started_at, Some(at), self.horizon);
            old.previous.push((session.to_string(), archived));
            old.session = None;
            old.session_started_at = at;
            old.session_bound_at = at;
            old.spans.project(at, None, self.horizon);
        }
        let parent_session = target_parent_session(&self.agents, &self.index, key, session);
        let Some(a) = self
            .agents
            .iter_mut()
            .find(|a| a.key() == key && a.ended_at.is_none())
        else {
            return false;
        };
        if a.session.as_deref() == Some(session) {
            return false;
        }
        if a.session.is_some() && at < a.session_bound_at {
            return false;
        }
        if let Some(old) = a.session.take() {
            if self.sessions.get(&old) == Some(&key) {
                self.sessions.remove(&old);
            }
            if key.process().is_some() {
                self.bindings.push(BindingChange::Close {
                    session: old.clone(),
                    key,
                    end: at,
                });
            }
            let mut archived = a.spans.rotate(at);
            archived.project(a.session_started_at, Some(at), self.horizon);
            a.previous.push((old, archived));
            a.session_started_at = at;
        }
        self.sightings.remove(&key);
        self.sessions.insert(session.to_string(), key);
        a.session = Some(session.to_string());
        a.session_bound_at = at;
        if key.process().is_some() {
            self.bindings.push(BindingChange::Open {
                session: session.to_string(),
                key,
                start: at,
                source,
            });
            if let Some(parent) = parent_session {
                self.parents.entry(session.to_string()).or_insert(parent);
            }
        }
        true
    }

    fn restore_snapshot(&mut self, state: crate::model::events::Snapshot, at: i64) -> bool {
        let mut changed = match self.bind(
            state.key,
            &state.session,
            state.since,
            Evidence::Snapshot {
                state: &state,
                now: at,
            },
        ) {
            Bound::Refused => return false,
            Bound::Unchanged => false,
            Bound::Changed => self.settle_binding(state.key, state.since),
        };
        if self.holder(&state.session) != Some(state.key) {
            return changed;
        }
        for mut event in self.unbound.take(&state.session, state.since) {
            if let EventKind::Hook(h) = &mut event.kind {
                h.key = Some(state.key);
            }
            changed |= self.apply(event);
        }
        if self
            .last_hooks
            .get(&state.key)
            .is_some_and(|last| *last > at)
        {
            return changed;
        }
        let agent = &self.agents[self.index[&state.key]];
        let harness = agent.harness;
        if state.status == Status::Idle && agent.spans.status_underlying() == Status::Limited {
            return changed;
        }
        let answers: Vec<_> = if state.status != Status::Permission {
            agent
                .spans
                .attention
                .iter()
                .filter(|s| s.writer.is_empty() && s.end.is_none() && s.start <= at)
                .map(|s| crate::model::events::AttentionAnswered {
                    key: state.key,
                    session: state.session.clone(),
                    start: s.start,
                    correlation: s.correlation.clone(),
                })
                .collect()
        } else {
            Vec::new()
        };
        for answer in answers {
            changed |= self.apply(Event {
                at,
                kind: EventKind::AttentionAnswered(answer),
            });
        }
        let current = self.agents[self.index[&state.key]]
            .spans
            .status_underlying();
        if current == state.status {
            return changed;
        }
        let action = match state.status {
            Status::Working => Action::RunStart,
            Status::Idle => Action::RunEnd,
            Status::Permission => Action::AttentionRaise,
            _ => unreachable!(),
        };
        changed
            | self.apply(Event {
                at,
                kind: EventKind::Hook(crate::model::events::Hook {
                    key: Some(state.key),
                    session: state.session,
                    writer: String::new(),
                    correlation: (state.status == Status::Permission)
                        .then(|| format!("{}:snapshot", harness.name())),
                    action,
                    user_input: state.user_input,
                    label: None,
                    tool: None,
                    hint: false,
                    model: None,
                    provider: None,
                    agent_type: None,
                }),
            })
    }

    pub fn contains(&self, key: AgentKey) -> bool {
        self.index.contains_key(&key)
    }

    pub fn defer_projection(&mut self, deferred: bool) {
        self.deferred = deferred;
        if deferred {
            return;
        }
        for agent in &mut self.agents {
            agent
                .spans
                .project(agent.session_started_at, agent.ended_at, self.horizon);
        }
    }

    pub(crate) fn sighting_answers(
        &mut self,
        sighting: &crate::model::events::BlockSighting,
        at: i64,
    ) -> Vec<Event> {
        let Some(agent) = self.agents.iter().find(|a| {
            a.key() == sighting.key
                && a.session.as_deref() == Some(&sighting.session)
                && a.ended_at.is_none()
                && !a.spans.is_suspended()
                && at >= a.session_bound_at
        }) else {
            self.sightings.remove(&sighting.key);
            return Vec::new();
        };
        let state = self.sightings.entry(sighting.key).or_default();
        if at <= state.at {
            return Vec::new();
        }
        state.at = at;
        if state.session != sighting.session
            || state.pane != sighting.pane
            || sighting.blocked.is_none()
        {
            state.requests.clear();
            state.session = sighting.session.clone();
            state.pane = sighting.pane.clone();
        }
        let open = |start: i64, correlation: &Option<String>| {
            agent.spans.attention.iter().any(|s| {
                s.writer.is_empty()
                    && s.end.is_none()
                    && s.start == start
                    && &s.correlation == correlation
            })
        };
        match sighting.blocked {
            Some(true) => {
                state.requests = agent
                    .spans
                    .attention
                    .iter()
                    .filter(|s| s.writer.is_empty() && s.end.is_none() && s.start <= at)
                    .map(|s| (s.start, s.correlation.clone()))
                    .collect();
                Vec::new()
            }
            Some(false) => std::mem::take(&mut state.requests)
                .into_iter()
                .filter(|(start, correlation)| open(*start, correlation))
                .map(|(start, correlation)| Event {
                    at,
                    kind: EventKind::AttentionAnswered(crate::model::events::AttentionAnswered {
                        key: sighting.key,
                        session: sighting.session.clone(),
                        start,
                        correlation,
                    }),
                })
                .collect(),
            None => Vec::new(),
        }
    }

    pub fn owner(&self, event: &Event) -> Option<AgentKey> {
        match &event.kind {
            EventKind::ProcessDetect(p) => Some(AgentKey::Process(p.process_key())),
            EventKind::ReportedDetect { serial, .. } | EventKind::ReportedEnd { serial } => {
                Some(AgentKey::Reported { serial: *serial })
            }
            EventKind::ProcessDeath(k) | EventKind::ProcessSuspend { key: k, .. } => {
                Some(AgentKey::Process(*k))
            }
            EventKind::SessionStart { key: k, .. } => Some(*k),
            EventKind::AttentionAnswered(a) => Some(a.key),
            EventKind::SessionSnapshot(s) => Some(s.key),
            EventKind::ChildObserved(c) => Some(c.key),
            EventKind::ToolWaitObserved(w) => Some(w.key),
            EventKind::WorkflowObserved { key, .. } => Some(*key),
            EventKind::WorkerObserved { child, .. } => Some(child.key),
            EventKind::Named { key, .. } => Some(*key),
            EventKind::Hook(h) => h
                .key
                .filter(|key| {
                    self.index
                        .get(key)
                        .is_some_and(|i| self.agents[*i].ended_at.is_none())
                })
                .or_else(|| self.sessions.get(&h.session).copied())
                .or(h.key),
            EventKind::TaskStarted(crate::model::events::TaskDeclared { key, session, .. })
            | EventKind::TaskEnded { key, session, .. }
            | EventKind::TaskSnapshot { key, session, .. } => key
                .filter(|key| {
                    self.index
                        .get(key)
                        .is_some_and(|i| self.agents[*i].ended_at.is_none())
                })
                .or_else(|| self.sessions.get(session).copied())
                .or(*key),
            EventKind::ProcessTreeObserved(diff) => Some(AgentKey::Process(diff.harness)),
            _ => None,
        }
    }

    pub fn prune(&mut self, ended_before: i64) -> usize {
        let before = self.agents.len();
        self.agents
            .retain(|a| a.ended_at.is_none_or(|end| end >= ended_before));
        let removed = before - self.agents.len();
        if removed == 0 {
            return 0;
        }
        self.index = self
            .agents
            .iter()
            .enumerate()
            .map(|(i, a)| (a.key(), i))
            .collect();
        let index = &self.index;
        self.sessions.retain(|_, key| index.contains_key(key));
        self.dirty.retain(|key| index.contains_key(key));
        self.last_hooks.retain(|key, _| index.contains_key(key));
        self.seen.retain(|key, _| index.contains_key(key));
        let sessions = &self.sessions;
        self.parents
            .retain(|session, _| sessions.contains_key(session));
        removed
    }
}

fn target_parent_session(
    agents: &[Agent],
    index: &HashMap<AgentKey, usize>,
    key: AgentKey,
    session: &str,
) -> Option<String> {
    let parent = agents.iter().find(|a| a.key() == key)?.parent?;
    let parent = &agents[*index.get(&AgentKey::Process(parent))?];
    if parent.ended_at.is_some() {
        return None;
    }
    parent.session.clone().filter(|s| s != session)
}

fn drain_runs(
    out: &mut Settled,
    key: AgentKey,
    session: &str,
    spans: &mut crate::model::spans::Spans,
    finished: bool,
) {
    let total = if finished {
        spans.settled.len() + spans.hot.len()
    } else {
        spans.settled.len()
    };
    let runs = spans
        .settled
        .iter()
        .chain(&spans.hot)
        .take(total)
        .filter(|run| run.end.is_some());
    let same = spans
        .runs_sent
        .iter()
        .zip(runs.clone())
        .take_while(|(sent, run)| sent == run)
        .count();
    if let Some(stale) = spans.runs_sent.get(same) {
        out.revised.push((key, session.into(), stale.start));
    }
    spans.runs_sent.truncate(same);
    for run in runs.skip(same) {
        spans.runs_sent.push(run.clone());
        let Some(end) = run.end else {
            continue;
        };
        out.runs.push(RunRow {
            key,
            session: session.into(),
            start: run.start,
            end,
            status: run.status as u8,
        });
    }
}

fn drain_attention(
    out: &mut Vec<ClosedAttention>,
    session: &str,
    spans: &mut crate::model::spans::Spans,
) {
    for (id, start, end, user_input, placeholder) in std::mem::take(&mut spans.closed_attention) {
        out.push(ClosedAttention {
            session: session.into(),
            id,
            start,
            end,
            user_input,
            placeholder,
        });
    }
}

fn drain_waits(
    out: &mut Vec<crate::settled::ClosedWait>,
    session: &str,
    spans: &mut crate::model::spans::Spans,
) {
    for (writer, start, end) in std::mem::take(&mut spans.closed_waits) {
        out.push(crate::settled::ClosedWait {
            session: session.into(),
            writer,
            start,
            end,
        });
    }
}

// Claude subagent usage ids are "{agent_id}:{message_id}"; Codex ids also contain ':'.
fn from_subagent(harness: crate::harness::Harness, message: &str) -> bool {
    harness == crate::harness::Harness::Claude && message.contains(':')
}

#[cfg(test)]
#[path = "switchboard_tests.rs"]
mod tests;
