use crate::agents::Agent;
use crate::events::{Action, Event, EventKind, Focus};
use crate::location::Location;
use crate::agents::AgentKey;
use crate::status::Status;
use crate::settled::{AgentRow, ClosedAttention, RunRow, Settled};
use std::collections::{HashMap, HashSet, VecDeque};

const ACTIVITY_EDGES: usize = 100_000;
const FOCUS_EDGES: usize = 100_000;

const MAX_UNBOUND: usize = 4096;

/// Evidence: where a session binding came from, with what that source must satisfy.
pub(crate) enum Evidence<'a> {
    Link,
    Hook(&'a crate::events::Hook),
    Snapshot { state: &'a crate::events::Snapshot, now: i64 },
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
    places: HashMap<Location, crate::events::Place>,
    claims: HashMap<Location, Status>,
    claim_source: &'static str,
    activity: VecDeque<(i64, bool)>,
    activity_new: Vec<(i64, bool)>,
    focus: VecDeque<(i64, Focus)>,
    focus_new: Vec<(i64, Focus)>,
    focus_seen: i64,
    dirty: HashSet<AgentKey>,
    deferred: bool,
    sightings: HashMap<AgentKey, Sighting>,
    unbound: UnboundHooks,
    last_hooks: HashMap<AgentKey, i64>,
}

impl Switchboard {
    pub fn new() -> Self {
        Self::default()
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
            EventKind::AttentionAnswered(a) => Some(a.key),
            EventKind::BlockSighting(t) => Some(t.key),
            EventKind::SessionSnapshot(s) => Some(s.key),
            EventKind::Tick => None,
            EventKind::ChildObserved(c) => Some(c.key),
            EventKind::WorkflowObserved { key, .. } => Some(*key),
            EventKind::WorkerObserved { child, .. } => Some(child.key),
            EventKind::Named { key, .. } => Some(*key),
            EventKind::Usage(_)
            | EventKind::Placement(_)
            | EventKind::StatusClaims(_)
            | EventKind::Activity { .. }
            | EventKind::Focus(_)
            | EventKind::Provided(_) => None,
        };
        let at = event.at;
        let mut changed = self.apply_inner(event);
        if let Some(key) = affected.filter(|_| changed) {
            self.dirty.insert(key);
        }
        if changed && affected.is_some() {
            changed |= self.sync_claims(affected, at);
        }
        if changed && !self.deferred {
            for agent in self
                .agents
                .iter_mut()
                .filter(|a| Some(a.key()) == affected)
            {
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
            changed |= agent
                .spans
                .set_claim(
                    self.claim_source,
                    agent.location.and_then(|l| self.claims.get(&l).copied()),
                    at,
                );
        }
        changed
    }

    fn detect(&mut self, agent: Agent) -> bool {
        let key = agent.key();
        if self.index.contains_key(&key) {
            return false;
        }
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
        a.ended_at = Some(at.max(a.observed_at));
        a.spans.close(at);
        true
    }

    fn apply_inner(&mut self, event: Event) -> bool {
        match event.kind {
            EventKind::ProcessDetect(process) => self.detect(Agent::new(process, event.at)),
            EventKind::ReportedDetect { source, serial, cwd } => {
                self.detect(Agent::reported(source, serial, cwd, event.at))
            }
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
                let mut changed = match self.bind(key, &hook.session, event.at, Evidence::Hook(&hook)) {
                    Bound::Refused => return false,
                    Bound::Unchanged => false,
                    Bound::Changed => self.settle_binding(key, event.at),
                };
                let agent = self
                    .agents
                    .iter_mut()
                    .find(|a| a.key() == key)
                    .unwrap();
                if let Some(label) = &hook.label
                    && agent.title != *label
                {
                    agent.title = label.clone();
                    changed = true;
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
                        && a.harness.rules().takes_snapshots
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
                    changed |= agent.spans.expire(event.at);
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
                    let mut run = crate::workflows::Run::legacy(&c);
                    run.updated_at = event.at;
                    agent.spans.observe_workflow(run)
                } else {
                    agent.spans.observe(c)
                }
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
                    if agent
                        .spans
                        .set_claim(
                            self.claim_source,
                            agent.location.and_then(|l| self.claims.get(&l).copied()),
                            event.at,
                        )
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
                    .back()
                    .is_some_and(|(at, state)| *state == active || event.at < *at)
                {
                    return false;
                }
                if self.activity.len() >= ACTIVITY_EDGES {
                    self.activity.pop_front();
                }
                self.activity.push_back((event.at, active));
                self.activity_new.push((event.at, active));
                true
            }
            EventKind::Focus(target) => {
                if self
                    .focus
                    .back()
                    .is_some_and(|(_, last)| *last == target || event.at < self.focus_seen)
                {
                    return false;
                }
                if self.focus.len() >= FOCUS_EDGES {
                    self.focus.pop_front();
                }
                let at = self
                    .focus
                    .back()
                    .map_or(event.at, |(last, _)| event.at.max(last + 1));
                self.focus_seen = event.at;
                self.focus.push_back((at, target.clone()));
                self.focus_new.push((at, target));
                true
            }
            EventKind::Usage(_) | EventKind::Provided(_) => false,
        }
    }

    pub fn agents(&self) -> std::slice::Iter<'_, Agent> {
        self.agents.iter()
    }

    pub fn activity(&self) -> &VecDeque<(i64, bool)> {
        &self.activity
    }

    pub fn focus(&self) -> &VecDeque<(i64, Focus)> {
        &self.focus
    }

    pub fn activity_around(&self, start: i64, end: i64) -> Vec<(i64, bool)> {
        around(&self.activity, start, end)
    }

    pub fn focus_around(&self, start: i64, end: i64) -> Vec<(i64, Focus)> {
        around(&self.focus, start, end)
    }

    pub fn trim_flushed(&mut self, activity_at: i64, focus_at: i64) {
        while self.activity.len() > 1 && self.activity.front().is_some_and(|e| e.0 < activity_at) {
            self.activity.pop_front();
        }
        while self.focus.len() > 1 && self.focus.front().is_some_and(|e| e.0 <= focus_at) {
            self.focus.pop_front();
        }
    }

    pub fn place(&self, location: Location) -> Option<crate::events::Place> {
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
                out.workflows.append(&mut spans.workflow_updates);
                out.workers.append(&mut spans.worker_updates);
            }
            if let Some(session) = &agent.session {
                drain_attention(&mut out.attention, session, &mut agent.spans);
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
            });
        }
        out.activity = std::mem::take(&mut self.activity_new);
        out.focus = std::mem::take(&mut self.focus_new);
        out
    }

    pub fn holder(&self, session: &str) -> Option<AgentKey> {
        self.sessions.get(session).copied().filter(|key| {
            self.index
                .get(key)
                .is_some_and(|i| self.agents[*i].ended_at.is_none())
        })
    }

    fn bind(&mut self, key: AgentKey, session: &str, at: i64, evidence: Evidence) -> Bound {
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
        if !self.rebind(key, session, at) {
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

    fn hook_binds(&self, key: AgentKey, hook: &crate::events::Hook, at: i64) -> Option<bool> {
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

    fn snapshot_binds(&self, state: &crate::events::Snapshot, at: i64) -> bool {
        let Some(agent) = self.agents.iter().find(|a| {
            a.key() == state.key
                && a.harness.rules().takes_snapshots
                && a.ended_at.is_none()
        }) else {
            return false;
        };
        if agent.session != state.previous
            || state.since < agent.observed_at
            || state.since > at
            || agent.session_bound_at > state.since
            || !matches!(state.status, Status::Working | Status::Idle | Status::Permission)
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

    fn rebind(&mut self, key: AgentKey, session: &str, at: i64) -> bool {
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
            let mut archived = old.spans.rotate(at);
            archived.project(old.session_started_at, Some(at), self.horizon);
            old.previous.push((session.to_string(), archived));
            old.session = None;
            old.session_started_at = at;
            old.session_bound_at = at;
            old.spans.project(at, None, self.horizon);
        }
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
            let mut archived = a.spans.rotate(at);
            archived.project(a.session_started_at, Some(at), self.horizon);
            a.previous.push((old, archived));
            a.session_started_at = at;
        }
        self.sightings.remove(&key);
        self.sessions.insert(session.to_string(), key);
        a.session = Some(session.to_string());
        a.session_bound_at = at;
        true
    }

    fn restore_snapshot(&mut self, state: crate::events::Snapshot, at: i64) -> bool {
        let mut changed = match self.bind(
            state.key,
            &state.session,
            state.since,
            Evidence::Snapshot { state: &state, now: at },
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
                .map(|s| crate::events::AttentionAnswered {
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
                kind: EventKind::Hook(crate::events::Hook {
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
        sighting: &crate::events::BlockSighting,
        at: i64,
    ) -> Vec<Event> {
        let Some(agent) = self.agents.iter().find(|a| {
            a.key() == sighting.key
                && a.harness.rules().takes_snapshots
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
        if state.session != sighting.session || state.pane != sighting.pane || sighting.blocked.is_none() {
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
                    kind: EventKind::AttentionAnswered(crate::events::AttentionAnswered {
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
        removed
    }
}

fn around<T: Clone>(edges: &VecDeque<(i64, T)>, start: i64, end: i64) -> Vec<(i64, T)> {
    let before = edges.partition_point(|e| e.0 < start);
    let inside = edges.partition_point(|e| e.0 < end);
    edges
        .range(before.saturating_sub(1)..(inside + 1).min(edges.len()))
        .cloned()
        .collect()
}

fn drain_runs(
    out: &mut Settled,
    key: AgentKey,
    session: &str,
    spans: &mut crate::spans::Spans,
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

fn drain_attention(out: &mut Vec<ClosedAttention>, session: &str, spans: &mut crate::spans::Spans) {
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

#[cfg(test)]
#[path = "switchboard_tests.rs"]
mod tests;
