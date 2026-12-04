//! Per agent activity, attention and status spans.

use crate::model::events::{Action, ChildObservation, Hook};
use crate::model::status::Status;
use crate::model::tasks::{Candidate, Classifier, Decided, EndReason, TaskId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub start: i64,
    pub end: Option<i64>,
    pub writer: String,
    pub correlation: Option<String>,
    pub user_input: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Spans {
    pub workflows: HashMap<String, crate::model::workflows::Run>,
    pub workers: HashMap<String, crate::model::workflows::Worker>,
    pub workflow_updates: Vec<crate::model::workflows::Run>,
    pub worker_updates: Vec<crate::model::workflows::Worker>,
    pub activity: Vec<Span>,
    pub attention: Vec<Span>,
    pub limits: Vec<Span>,
    pub suspended: Vec<Span>,
    pub tool_waits: Vec<Span>,
    now: i64,
    pub closed_waits: Vec<(String, i64, i64)>,
    edges: HashMap<(String, bool, Option<String>), (i64, bool)>,
    stopped: HashMap<String, i64>,
    pending: HashMap<String, Vec<(String, String, i64)>>,
    pub idle: bool,
    pub idle_hint: bool,
    pub idle_since: Option<i64>,
    pub settled: Vec<StatusSpan>,
    pub hot: Vec<StatusSpan>,
    pub claimed: Vec<StatusSpan>,
    claim_source: &'static str,
    pub children: HashMap<String, Child>,
    seen: HashSet<u64>,
    pub closed: Vec<(String, String, i64, i64)>,
    pub closed_attention: Vec<(String, i64, i64, bool, bool)>,
    pub runs_sent: Vec<StatusSpan>,
    pub tasks: crate::model::tasks::Tasks,
    pub wakes: bool,
    pub classifier: Arc<Classifier>,
}

#[derive(Debug, Clone)]
pub struct Child {
    pub label: String,
    pub last_activity: i64,
    pub activity_observed: i64,
    pub placeholder: bool,
    pub ended: bool,
    pub blocking: bool,
    pub in_flight: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Evidence {
    pub kind: &'static str,
    pub status: Status,
    pub start: i64,
    pub writer: String,
    pub correlation: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Explanation {
    pub status: Status,
    pub deciding: Option<Evidence>,
    pub rest: Vec<Evidence>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StatusSpan {
    pub start: i64,
    pub end: Option<i64>,
    pub status: Status,
}

fn between(held: Candidate) -> Option<Status> {
    match held {
        Candidate::Waiting => Some(Status::Waiting),
        Candidate::Scheduled => Some(Status::Scheduled),
        _ => None,
    }
}

impl Spans {
    pub fn new(wakes: bool) -> Self {
        Self {
            wakes,
            ..Self::default()
        }
    }

    pub fn is_suspended(&self) -> bool {
        self.suspended.iter().any(|s| s.end.is_none())
    }

    pub fn status(&self) -> Status {
        if self.is_suspended() {
            Status::Suspended
        } else {
            self.status_underlying()
        }
    }

    fn tasked(&self, at: Option<i64>) -> (Candidate, Decided) {
        self.tasks.between_turns(at, self.wakes, &self.classifier)
    }

    fn blocked(&self, open: impl Fn(&Span) -> bool) -> bool {
        self.activity.iter().any(|s| {
            !s.writer.is_empty()
                && open(s)
                && self.children.get(&s.writer).is_some_and(|c| c.blocking)
        })
    }

    pub fn status_underlying(&self) -> Status {
        let workflow = self.workflows.values().any(|run| run.end.is_none())
            || self.tasked(None).0 == Candidate::Delegating;
        let waiting = self.idle.then(|| between(self.tasked(None).0)).flatten();
        if let Some(run) = self.claimed.last().filter(|s| {
            s.end.is_none() && (s.status != Status::Idle || !(workflow || waiting.is_some()))
        }) {
            run.status
        } else if self.attention.iter().any(|s| s.end.is_none()) {
            Status::Permission
        } else if self
            .activity
            .iter()
            .any(|s| s.end.is_none() && s.writer.is_empty())
            && !self.blocked(|s| s.end.is_none())
        {
            Status::Working
        } else if workflow || self.activity.iter().any(|s| s.end.is_none()) {
            Status::Delegating
        } else if self.limits.iter().any(|s| s.end.is_none()) {
            Status::Limited
        } else if let Some(status) = waiting {
            status
        } else if self.idle {
            Status::Idle
        } else {
            Status::Unknown
        }
    }

    pub fn waiting_on(&self) -> Vec<crate::model::tasks::Held> {
        if !matches!(
            self.status_underlying(),
            Status::Waiting | Status::Scheduled
        ) {
            return Vec::new();
        }
        self.tasks.held(&self.classifier, false)
    }

    pub fn services(&self) -> Vec<crate::model::tasks::Held> {
        self.tasks.held(&self.classifier, true)
    }

    pub fn explain(&self) -> Explanation {
        let open = |spans: &[Span], kind: &'static str, status: Status| {
            spans
                .iter()
                .filter(|s| s.end.is_none())
                .map(|s| Evidence {
                    kind,
                    status,
                    start: s.start,
                    writer: s.writer.clone(),
                    correlation: s.correlation.clone(),
                })
                .collect::<Vec<_>>()
        };
        let mut found: Vec<Evidence> = Vec::new();
        found.extend(open(&self.suspended, "suspended", Status::Suspended));
        let (held, decided) = self.tasked(None);
        let workflow =
            self.workflows.values().any(|run| run.end.is_none()) || held == Candidate::Delegating;
        let waiting = self.idle.then(|| between(held)).flatten();
        if let Some(run) = self.claimed.last().filter(|s| {
            s.end.is_none() && (s.status != Status::Idle || !(workflow || waiting.is_some()))
        }) {
            found.push(Evidence {
                kind: self.claim_source,
                status: run.status,
                start: run.start,
                writer: String::new(),
                correlation: None,
            });
        }
        found.extend(open(&self.attention, "attention", Status::Permission));
        let (root, child): (Vec<_>, Vec<_>) = open(&self.activity, "activity", Status::Working)
            .into_iter()
            .partition(|e| e.writer.is_empty());
        let root_status = if self.blocked(|s| s.end.is_none()) {
            Status::Delegating
        } else {
            Status::Working
        };
        found.extend(root.into_iter().map(|e| Evidence {
            status: root_status,
            ..e
        }));
        found.extend(child.into_iter().map(|e| Evidence {
            status: Status::Delegating,
            ..e
        }));
        let mut workflows: Vec<_> = self
            .workflows
            .values()
            .filter(|run| run.end.is_none())
            .collect();
        workflows.sort_by_key(|run| (&run.id, run.start));
        found.extend(workflows.into_iter().map(|run| Evidence {
            kind: "workflow",
            status: Status::Delegating,
            start: run.start,
            writer: run.id.clone(),
            correlation: None,
        }));
        let task = |kind: &'static str, status: Status, id: &TaskId| {
            let task = self.tasks.task(id)?;
            let writer = match id {
                TaskId::Harness(id) => id.clone(),
                TaskId::Process(key) => format!("{}:{}", key.pid, key.starttime),
            };
            Some(Evidence {
                kind,
                status,
                start: task.start,
                writer,
                correlation: None,
            })
        };
        if let Decided::Agent(id) = &decided {
            found.extend(task("agent task", Status::Delegating, id));
        }
        found.extend(open(&self.limits, "usage limit", Status::Limited));
        if let Some(status) = waiting
            && let Decided::Work(id, _) | Decided::Timer(id) = &decided
        {
            found.extend(task(
                if status == Status::Scheduled {
                    "scheduled task"
                } else {
                    "waiting task"
                },
                status,
                id,
            ));
        }
        if self.idle {
            found.push(Evidence {
                kind: "idle",
                status: Status::Idle,
                start: self.idle_since.unwrap_or_default(),
                writer: String::new(),
                correlation: None,
            });
        }
        let mut found = found.into_iter();
        let deciding = found.next();
        Explanation {
            status: deciding.as_ref().map_or(Status::Unknown, |e| e.status),
            deciding,
            rest: found.collect(),
        }
    }

    pub fn set_claim(&mut self, source: &'static str, status: Option<Status>, at: i64) -> bool {
        let open = self.claimed.last_mut().filter(|s| s.end.is_none());
        match (open, status) {
            (None, None) => return false,
            (Some(run), Some(status)) if run.status == status => return false,
            (Some(run), _) => run.end = Some(at.max(run.start)),
            (None, Some(_)) => {}
        }
        if let Some(status) = status {
            self.claim_source = source;
            if self.claimed.len() >= 256 {
                self.claimed.remove(0);
            }
            self.claimed.push(StatusSpan {
                start: at,
                end: None,
                status,
            });
        }
        true
    }

    pub fn set_suspended(&mut self, suspended: bool, at: i64) -> bool {
        let open = self.suspended.last_mut().filter(|s| s.end.is_none());
        match (open, suspended) {
            (Some(_), true) | (None, false) => return false,
            (Some(span), false) => span.end = Some(at.max(span.start)),
            (None, true) => {
                let floor = self.suspended.last().and_then(|s| s.end).unwrap_or(at);
                if self.suspended.len() >= 256 {
                    self.suspended.remove(0);
                }
                self.suspended.push(Span {
                    start: at.max(floor),
                    end: None,
                    writer: String::new(),
                    correlation: None,
                    user_input: false,
                });
            }
        }
        true
    }

    pub fn close(&mut self, at: i64) {
        let before = self.open_children();
        let waiting = self.open_attention();
        self.close_waits(at);
        self.close_raw(at);
        self.tasks.close(at);
        self.record_closed(before);
        self.record_attention(waiting);
    }

    pub fn close_session(&mut self, at: i64) {
        let suspended = self.is_suspended();
        self.close(at);
        self.set_suspended(suspended, at);
    }

    pub fn rotate(&mut self, at: i64) -> Spans {
        let mut old = std::mem::take(self);
        self.tasks.adopt_tree(&mut old.tasks);
        self.wakes = old.wakes;
        self.classifier = old.classifier.clone();
        old.close_session(at);
        self.suspended
            .extend(old.suspended.pop_if(|s| s.end.is_none()));
        old
    }

    fn close_raw(&mut self, at: i64) {
        for run in self.workflows.values_mut().filter(|run| run.end.is_none()) {
            run.end = Some(
                at.min(run.last_activity.saturating_add(120_000))
                    .max(run.start),
            );
            run.status = "interrupted".into();
            run.updated_at = at;
            self.workflow_updates.push(run.clone());
        }
        if let Some(run) = self.claimed.last_mut().filter(|s| s.end.is_none()) {
            run.end = Some(at.max(run.start));
        }
        for span in self
            .activity
            .iter_mut()
            .chain(self.attention.iter_mut())
            .chain(self.limits.iter_mut())
            .chain(self.suspended.iter_mut())
        {
            if span.end.is_some() {
                continue;
            }
            let stop = self
                .children
                .get(&span.writer)
                .filter(|_| !span.writer.is_empty())
                .map_or(at, |c| at.min(c.last_activity.saturating_add(120_000)));
            span.end = Some(stop.max(span.start));
        }
    }

    pub fn apply(&mut self, hook: &Hook, at: i64) -> bool {
        let before = self.open_children();
        let waiting = self.open_attention();
        self.now = self.now.max(at);
        let changed = self.apply_raw(hook, at);
        self.record_closed(before);
        self.record_attention(waiting);
        changed
    }

    pub(crate) fn answer(
        &mut self,
        answer: &crate::model::events::AttentionAnswered,
        at: i64,
    ) -> bool {
        if at < answer.start {
            return false;
        }
        let Some(span) = self.attention.iter_mut().find(|s| {
            s.writer.is_empty()
                && s.end.is_none()
                && s.start == answer.start
                && s.correlation == answer.correlation
        }) else {
            return false;
        };
        span.end = Some(at);
        let key = (String::new(), true, answer.correlation.clone());
        let edge = self.edges.entry(key).or_insert((at, true));
        if at >= edge.0 {
            *edge = (at, true);
        }
        if let Some(calls) = self.pending.get_mut("") {
            calls.retain(|(_, id, start)| *start > at || answer.correlation.as_ref() != Some(id));
        }
        true
    }

    fn apply_raw(&mut self, hook: &Hook, at: i64) -> bool {
        self.pending.retain(|_, calls| !calls.is_empty());
        if hook.action == Action::RunLimited {
            let ended = Hook {
                action: Action::RunFailed,
                ..hook.clone()
            };
            let mut changed = self.apply_raw(&ended, at);
            let newer = self
                .activity
                .iter()
                .any(|s| s.writer.is_empty() && s.start > at);
            if hook.writer.is_empty() && !newer && !self.limits.iter().any(|s| s.end.is_none()) {
                self.limits.push(Span {
                    start: at,
                    end: None,
                    writer: String::new(),
                    correlation: None,
                    user_input: false,
                });
                changed = true;
            }
            return changed;
        }
        let mut resumed = false;
        match hook.action {
            Action::ToolStart => {
                let (Some(tool), Some(id)) = (&hook.tool, &hook.correlation) else {
                    return false;
                };
                if self.pending.len() >= 256 && !self.pending.contains_key(&hook.writer) {
                    return false;
                }
                let calls = self.pending.entry(hook.writer.clone()).or_default();
                if calls.len() >= 32 {
                    calls.remove(0);
                }
                calls.push((tool.clone(), id.clone(), at));
                let mut changed = false;
                for span in self
                    .attention
                    .iter_mut()
                    .filter(|s| s.writer == hook.writer && s.end.is_none() && s.start <= at)
                {
                    span.end = Some(at);
                    changed = true;
                }
                if !hook.writer.is_empty() {
                    return changed;
                }
                return self.resume_root(at) || changed;
            }
            Action::AttentionRaise if hook.user_input && hook.correlation.is_some() => {
                if let (Some(tool), Some(id)) = (&hook.tool, &hook.correlation)
                    && (self.pending.len() < 256 || self.pending.contains_key(&hook.writer))
                {
                    let calls = self.pending.entry(hook.writer.clone()).or_default();
                    if !calls.iter().any(|(t, c, _)| t == tool && c == id) {
                        if calls.len() >= 32 {
                            calls.remove(0);
                        }
                        calls.push((tool.clone(), id.clone(), at));
                    }
                }
            }
            Action::AttentionClear => {
                if let (Some(calls), Some(id)) =
                    (self.pending.get_mut(&hook.writer), &hook.correlation)
                {
                    calls.retain(|(_, call, _)| call != id);
                }
                resumed = hook.writer.is_empty()
                    && hook.tool.is_some()
                    && self.stopped.contains_key("")
                    && self.resume_root(at);
            }
            Action::RunEnd | Action::RunFailed if hook.correlation.is_none() => {
                self.pending.remove(&hook.writer);
            }
            Action::AttentionRaise if hook.correlation.is_none() => {
                let adopted = self.pending.get_mut(&hook.writer).and_then(|calls| {
                    let i = calls.iter().position(|(tool, _, start)| {
                        Some(tool) == hook.tool.as_ref() && *start <= at
                    })?;
                    Some(calls.remove(i).1)
                });
                if let Some(id) = adopted {
                    let hook = Hook {
                        correlation: Some(id),
                        ..hook.clone()
                    };
                    return self.apply_raw(&hook, at);
                }
            }
            _ => {}
        }
        if !hook.writer.is_empty() && !self.children.contains_key(&hook.writer) {
            if hook.action != Action::AttentionRaise || self.children.len() >= 128 {
                return false;
            }
            self.saw(&hook.writer);
            self.children.insert(
                hook.writer.clone(),
                Child {
                    label: String::new(),
                    last_activity: at,
                    activity_observed: i64::MIN,
                    placeholder: true,
                    ended: false,
                    blocking: false,
                    in_flight: false,
                },
            );
        }
        let mut filled = false;
        if !hook.writer.is_empty()
            && let Some(kind) = hook.agent_type.as_deref().filter(|k| !k.is_empty())
            && let Some(child) = self.children.get_mut(&hook.writer)
            && child.label.is_empty()
        {
            child.label = kind.to_owned();
            filled = true;
        }
        let attention = matches!(hook.action, Action::AttentionRaise | Action::AttentionClear);
        let key = (hook.writer.clone(), attention, hook.correlation.clone());
        let closing = matches!(
            hook.action,
            Action::RunEnd | Action::RunFailed | Action::AttentionClear
        );
        if self
            .edges
            .get(&key)
            .is_some_and(|(last, closed)| at < *last || (at == *last && *closed))
        {
            return false;
        }
        if !closing
            && self
                .stopped
                .get(&hook.writer)
                .is_some_and(|last| at <= *last)
        {
            return false;
        }
        let mut changed = resumed || filled;
        let spans = if attention {
            &mut self.attention
        } else {
            &mut self.activity
        };
        match hook.action {
            Action::RunStart | Action::AttentionRaise => {
                if !spans.iter().any(|s| {
                    s.end.is_none() && s.writer == hook.writer && s.correlation == hook.correlation
                }) {
                    changed = true;
                    spans.push(Span {
                        start: at,
                        end: None,
                        writer: hook.writer.clone(),
                        correlation: hook.correlation.clone(),
                        user_input: hook.user_input,
                    });
                    if !attention && hook.writer.is_empty() {
                        for span in self.limits.iter_mut().filter(|s| s.end.is_none()) {
                            span.end = Some(at.max(span.start));
                        }
                    }
                }
                if hook.action == Action::RunStart && hook.writer.is_empty() {
                    self.tasks.turn_started(at);
                    self.idle_hint = false;
                    // A new prompt supersedes any root dialog left open by Esc.
                    for span in self
                        .attention
                        .iter_mut()
                        .filter(|s| s.writer.is_empty() && s.end.is_none() && s.start <= at)
                    {
                        span.end = Some(at);
                        changed = true;
                    }
                }
            }
            Action::RunEnd | Action::RunFailed => {
                for span in spans
                    .iter_mut()
                    .filter(|s| s.writer == hook.writer && s.end.is_none())
                {
                    if hook.correlation.is_none() || span.correlation == hook.correlation {
                        span.end = Some(at.max(span.start));
                        changed = true;
                    }
                }
                for span in self
                    .attention
                    .iter_mut()
                    .filter(|s| s.writer == hook.writer && s.end.is_none())
                {
                    if span.start <= at
                        && (hook.correlation.is_none() || span.correlation == hook.correlation)
                    {
                        span.end = Some(at);
                        changed = true;
                    }
                }
                if hook.writer.is_empty() {
                    self.tasks.turn_ended(at, hook.hint);
                    changed |= !self.idle;
                    self.idle = true;
                    self.idle_hint = hook.hint;
                    self.idle_since = Some(self.idle_since.map_or(at, |old| old.min(at)));
                }
                if hook.correlation.is_none() {
                    self.stopped.insert(hook.writer.clone(), at);
                }
            }
            Action::AttentionClear => {
                for span in spans
                    .iter_mut()
                    .filter(|s| s.writer == hook.writer && s.end.is_none())
                {
                    if hook.correlation.is_some() && span.correlation == hook.correlation {
                        span.end = Some(at.max(span.start));
                        changed = true;
                    }
                }
            }
            _ => return false,
        }
        self.edges.insert(key, (at, closing));
        changed
    }

    fn resume_root(&mut self, at: i64) -> bool {
        if self.stopped.get("").is_some_and(|last| at <= *last) {
            return false;
        }
        if self
            .activity
            .iter()
            .any(|s| s.writer.is_empty() && s.end.is_none())
        {
            return false;
        }
        self.activity.push(Span {
            start: at,
            end: None,
            writer: String::new(),
            correlation: None,
            user_input: false,
        });
        self.tasks.turn_resumed(at);
        self.idle_hint = false;
        for span in self.limits.iter_mut().filter(|s| s.end.is_none()) {
            span.end = Some(at.max(span.start));
        }
        true
    }

    pub fn heartbeat(&mut self, writer: &str, at: i64) -> bool {
        if writer.is_empty() {
            return false;
        }
        let mut changed = false;
        let workflow_id = self
            .workers
            .get(writer)
            .map(|worker| worker.workflow.as_str());
        for run in self.workflows.values_mut() {
            if workflow_id == Some(run.id.as_str())
                && matches!(run.status.as_str(), "running" | "stalled")
                && at > run.last_activity
                && at - run.last_activity <= 30 * 60_000
            {
                run.last_activity = at;
                run.updated_at = at;
                run.end = None;
                run.status = "running".into();
                self.workflow_updates.push(run.clone());
                changed = true;
            }
        }
        for (id, child) in self.children.iter_mut() {
            let run = id.starts_with("wf_");
            if child.placeholder
                || child.ended
                || !(run || id == writer)
                || at <= child.last_activity
                || at - child.last_activity > 30 * 60_000
            {
                continue;
            }
            child.last_activity = at;
            let latest = self
                .activity
                .iter_mut()
                .filter(|s| &s.writer == id && s.correlation.as_deref() == Some("artifact"))
                .max_by_key(|s| s.start);
            if let Some(span) = latest
                && span.end.is_some_and(|end| at - end <= 120_000)
            {
                span.end = None;
            }
            changed = true;
        }
        changed
    }

    pub fn observe(&mut self, record: ChildObservation) -> bool {
        if record.id.starts_with("wf_") {
            return self.observe_workflow(crate::model::workflows::Run::legacy(&record));
        }
        let before = self.open_children();
        let waiting = self.open_attention();
        let changed = self.observe_raw(record);
        self.record_closed(before);
        self.record_attention(waiting);
        changed
    }

    pub fn observe_wait(&mut self, writer: &str, start: i64, end: Option<i64>) -> bool {
        let wait_end = end.unwrap_or(i64::MAX);
        let matched = self.tool_waits.iter_mut().find(|s| {
            s.writer == writer && s.start <= wait_end && start <= s.end.unwrap_or(i64::MAX)
        });
        let Some(span) = matched else {
            if self.tool_waits.len() >= 1024 {
                self.tool_waits.remove(0);
            }
            self.tool_waits.push(Span {
                start,
                end,
                writer: writer.into(),
                correlation: None,
                user_input: false,
            });
            if let Some(end) = end {
                self.closed_waits.push((writer.into(), start, end));
            }
            return true;
        };
        let before = (span.start, span.end);
        span.start = span.start.min(start);
        span.end = match (span.end, end) {
            (_, None) => None,
            (None, Some(end)) => Some(end),
            (Some(old), Some(end)) => Some(old.max(end)),
        };
        if (span.start, span.end) == before {
            return false;
        }
        if let Some(end) = span.end {
            self.closed_waits.push((writer.into(), span.start, end));
        }
        true
    }

    fn close_waits(&mut self, at: i64) -> bool {
        let mut changed = false;
        for span in self.tool_waits.iter_mut().filter(|s| s.end.is_none()) {
            let stop = if at - span.start >= crate::model::bursts::BACKGROUND_LIMIT_MS {
                span.start + crate::model::bursts::BACKGROUND_LIMIT_MS
            } else {
                let child = self
                    .children
                    .get(&span.writer)
                    .filter(|_| !span.writer.is_empty());
                child.map_or(at, |c| at.min(c.last_activity.saturating_add(120_000)))
            };
            span.end = Some(stop.max(span.start));
            self.closed_waits
                .push((span.writer.clone(), span.start, stop.max(span.start)));
            changed = true;
        }
        changed
    }

    fn expire_waits(&mut self, at: i64) -> bool {
        let mut changed = false;
        for span in self.tool_waits.iter_mut().filter(|s| s.end.is_none()) {
            if at - span.start < crate::model::bursts::BACKGROUND_LIMIT_MS {
                continue;
            }
            let stop = span.start + crate::model::bursts::BACKGROUND_LIMIT_MS;
            span.end = Some(stop);
            self.closed_waits
                .push((span.writer.clone(), span.start, stop));
            changed = true;
        }
        changed
    }

    pub fn observe_workflow(&mut self, run: crate::model::workflows::Run) -> bool {
        let id = run.id.clone();
        let changed = if let Some(old) = self.workflows.get_mut(&id) {
            old.merge(run)
        } else {
            self.workflows.insert(id.clone(), run);
            true
        };
        if changed {
            self.workflow_updates.push(self.workflows[&id].clone());
        }
        changed
    }

    pub fn observe_worker(&mut self, worker: crate::model::workflows::Worker) -> bool {
        if self.workers.get(&worker.id) == Some(&worker) {
            return false;
        }
        self.worker_updates.push(worker.clone());
        self.workers.insert(worker.id.clone(), worker);
        true
    }

    fn observe_raw(&mut self, record: ChildObservation) -> bool {
        self.saw(&record.id);
        if self
            .children
            .get(&record.id)
            .is_some_and(|c| !c.placeholder && record.last_activity < c.activity_observed)
        {
            return false;
        }
        if self.children.len() >= 128 && !self.children.contains_key(&record.id) {
            let stale = self
                .children
                .iter()
                .filter(|(_, c)| {
                    c.ended || c.last_activity.saturating_add(120_000) <= record.last_activity
                })
                .min_by_key(|(_, c)| c.last_activity)
                .map(|(id, _)| id.clone());
            let Some(stale) = stale else {
                return false;
            };
            self.children.remove(&stale);
        }
        let old = self.children.get(&record.id);
        if old.is_some_and(|c| {
            !c.placeholder
                && c.activity_observed == record.last_activity
                && c.label == record.label
                && c.ended == record.end.is_some()
                && c.in_flight == record.in_flight
        }) {
            return false;
        }
        let record_end = record.end.unwrap_or(i64::MAX);
        let matched = self.activity.iter().position(|s| {
            s.writer == record.id
                && s.correlation.as_deref() == Some("artifact")
                && s.start <= record_end
                && record.start <= s.end.unwrap_or(i64::MAX)
        });
        let covered = matched.is_some_and(|i| {
            self.activity[i]
                .end
                .is_some_and(|end| end >= record.last_activity)
        });
        let reopen =
            !covered && old.is_none_or(|c| c.placeholder || record.last_activity > c.last_activity);
        let last_activity = old
            .filter(|c| !c.placeholder)
            .map_or(record.last_activity, |c| {
                c.last_activity.max(record.last_activity)
            });
        self.children.insert(
            record.id.clone(),
            Child {
                label: record.label,
                last_activity,
                activity_observed: record.last_activity,
                placeholder: false,
                ended: record.end.is_some(),
                blocking: record.blocking,
                in_flight: record.in_flight,
            },
        );
        if let Some(span) = matched.map(|i| &mut self.activity[i]) {
            span.start = span.start.min(record.start);
            let previous_end = span.end;
            if record.end.is_some() || reopen {
                span.end = record.end;
            }
            if let (Some(old_end), Some(end)) = (previous_end, record.end)
                && old_end != end
            {
                let label = self.children[&record.id].label.clone();
                self.closed
                    .push((record.id.clone(), label, span.start, end));
            }
        } else {
            if let Some(end) = record.end {
                let label = self.children[&record.id].label.clone();
                self.closed
                    .push((record.id.clone(), label, record.start, end));
            }
            self.activity.push(Span {
                start: record.start,
                end: record.end,
                writer: record.id.clone(),
                correlation: Some("artifact".into()),
                user_input: false,
            });
        }
        if let Some(end) = record.end {
            for span in self
                .attention
                .iter_mut()
                .filter(|s| s.writer == record.id && s.end.is_none())
            {
                span.end = Some(end.max(span.start));
            }
            self.tasks
                .ended(&TaskId::Harness(record.id.clone()), EndReason::Exited, end);
        }
        true
    }

    fn open_children(&self) -> Vec<(usize, String)> {
        self.activity
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.writer.is_empty() && s.end.is_none())
            .map(|(i, s)| {
                let label = self
                    .children
                    .get(&s.writer)
                    .map(|c| c.label.clone())
                    .unwrap_or_default();
                (i, label)
            })
            .collect()
    }

    fn record_closed(&mut self, before: Vec<(usize, String)>) {
        for (i, known) in before {
            let span = &self.activity[i];
            let Some(end) = span.end else {
                continue;
            };
            let label = self
                .children
                .get(&span.writer)
                .map(|c| c.label.clone())
                .unwrap_or(known);
            self.closed
                .push((span.writer.clone(), label, span.start, end));
        }
    }

    fn open_attention(&self) -> Vec<usize> {
        self.attention
            .iter()
            .enumerate()
            .filter(|(_, s)| !s.writer.is_empty() && s.end.is_none())
            .map(|(i, _)| i)
            .collect()
    }

    fn record_attention(&mut self, before: Vec<usize>) {
        for i in before {
            let span = &self.attention[i];
            let Some(end) = span.end else {
                continue;
            };
            let placeholder = self
                .children
                .get(&span.writer)
                .is_some_and(|c| c.placeholder);
            self.closed_attention.push((
                span.writer.clone(),
                span.start,
                end,
                span.user_input,
                placeholder,
            ));
        }
    }

    fn saw(&mut self, id: &str) {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        id.hash(&mut hasher);
        self.seen.insert(hasher.finish());
    }

    pub fn children_seen(&self) -> u64 {
        self.seen.len() as u64
    }

    fn child_open(&self, id: &String) -> bool {
        self.activity
            .iter()
            .any(|s| &s.writer == id && s.end.is_none())
            || self
                .attention
                .iter()
                .any(|s| &s.writer == id && s.end.is_none())
    }

    pub fn live_children(&self) -> usize {
        self.children
            .keys()
            .filter(|id| self.child_open(id))
            .count()
    }

    pub fn subagents(&self) -> Vec<(String, String, bool)> {
        let mut out: Vec<_> = self
            .children
            .iter()
            .map(|(id, c)| (id.clone(), c.label.clone(), self.child_open(id)))
            .collect();
        out.sort();
        out
    }

    pub fn expire(&mut self, at: i64) -> bool {
        let before = self.open_children();
        let waiting = self.open_attention();
        let status = self.status_underlying();
        self.now = self.now.max(at);
        let changed =
            self.expire_raw(at) | self.expire_waits(at) | (status != self.status_underlying());
        self.record_closed(before);
        self.record_attention(waiting);
        changed
    }

    fn expire_raw(&mut self, at: i64) -> bool {
        self.pending.retain(|_, calls| {
            calls.retain(|(_, _, started)| at.saturating_sub(*started) < 30 * 60_000);
            !calls.is_empty()
        });
        let mut changed = false;
        for run in self.workflows.values_mut().filter(|run| run.end.is_none()) {
            let stop = run.last_activity.saturating_add(120_000);
            if at >= stop {
                run.end = Some(stop.max(run.start));
                run.status = "stalled".into();
                run.updated_at = at;
                self.workflow_updates.push(run.clone());
                changed = true;
            }
        }
        for (id, child) in &self.children {
            let stop = child.last_activity.saturating_add(120_000);
            if at < stop {
                continue;
            }
            let call_open = self.pending.get(id).is_some_and(|calls| {
                calls
                    .iter()
                    .any(|(_, _, started)| at - started < 30 * 60_000)
            });
            if call_open || (child.in_flight && at - child.last_activity < 30 * 60_000) {
                continue;
            }
            for span in self
                .activity
                .iter_mut()
                .filter(|s| &s.writer == id && s.end.is_none())
            {
                span.end = Some(stop.max(span.start));
                changed = true;
            }
            if child.placeholder {
                for span in self
                    .attention
                    .iter_mut()
                    .filter(|s| &s.writer == id && s.end.is_none())
                {
                    span.end = Some(stop.max(span.start));
                    changed = true;
                }
            }
        }
        let mut writers: HashMap<&str, (bool, Option<i64>)> = HashMap::new();
        for span in &self.activity {
            let entry = writers.entry(span.writer.as_str()).or_default();
            entry.0 |= span.end.is_none();
            entry.1 = entry.1.max(span.end);
        }
        let waiting: HashSet<&str> = self
            .attention
            .iter()
            .filter(|s| s.end.is_none())
            .map(|s| s.writer.as_str())
            .collect();
        let before = self.children.len();
        self.children.retain(|id, child| {
            if waiting.contains(id.as_str()) {
                return true;
            }
            let (open, latest) = writers.get(id.as_str()).copied().unwrap_or_default();
            if open {
                return true;
            }
            latest
                .unwrap_or(child.last_activity)
                .saturating_add(120_000)
                > at
        });
        changed || self.children.len() != before
    }

    pub fn project(&mut self, start: i64, end: Option<i64>, horizon: i64) {
        let mut points = vec![start];
        if let Some(end) = end {
            points.push(end);
        }
        if let Some(at) = self.idle_since {
            points.push(at.max(start));
        }
        for span in self.activity.iter().chain(&self.attention) {
            points.push(span.start.max(start));
            if let Some(at) = span.end {
                points.push(at.max(start));
            }
        }
        for run in self.workflows.values() {
            points.push(run.start.max(start));
            if let Some(at) = run.end {
                points.push(at.max(start));
            }
        }
        for span in self.limits.iter().chain(&self.suspended) {
            points.push(span.start.max(start));
            if let Some(at) = span.end {
                points.push(at.max(start));
            }
        }
        for run in &self.claimed {
            points.push(run.start.max(start));
            if let Some(at) = run.end {
                points.push(at.max(start));
            }
        }
        for task in self.tasks.tasks() {
            points.push(task.start.max(start));
            if let Some((at, _)) = task.end {
                points.push(at.max(start));
            }
        }
        points.sort_unstable();
        points.dedup();
        points.retain(|at| end.is_none_or(|end| *at <= end));
        let mut runs: Vec<StatusSpan> = Vec::new();
        for (i, at) in points.iter().copied().enumerate() {
            if end == Some(at) {
                break;
            }
            let contains = |s: &&Span| s.start <= at && s.end.is_none_or(|end| end > at);
            let held = self.tasked(Some(at)).0;
            let idle = self.idle_since.is_some_and(|idle| idle <= at);
            let workflow = self
                .workflows
                .values()
                .any(|run| run.start <= at && run.end.is_none_or(|end| end > at))
                || held == Candidate::Delegating;
            let waiting = idle.then(|| between(held)).flatten();
            let status = if self.suspended.iter().any(|s| contains(&s)) {
                Status::Suspended
            } else if let Some(run) = self.claimed.iter().find(|s| {
                s.start <= at
                    && s.end.is_none_or(|end| end > at)
                    && (s.status != Status::Idle || !(workflow || waiting.is_some()))
            }) {
                run.status
            } else if self.attention.iter().any(|s| contains(&s)) {
                Status::Permission
            } else if self
                .activity
                .iter()
                .filter(contains)
                .any(|s| s.writer.is_empty())
                && !self.blocked(|s| contains(&s))
            {
                Status::Working
            } else if workflow || self.activity.iter().any(|s| contains(&s)) {
                Status::Delegating
            } else if self.limits.iter().any(|s| contains(&s)) {
                Status::Limited
            } else if let Some(status) = waiting {
                status
            } else if idle {
                Status::Idle
            } else {
                Status::Unknown
            };
            let stop = points.get(i + 1).copied().or(end);
            if let Some(last) = runs.last_mut().filter(|s| s.status == status) {
                last.end = stop;
            } else {
                runs.push(StatusSpan {
                    start: at,
                    end: stop,
                    status,
                });
            }
        }
        self.settled.clear();
        self.hot.clear();
        for run in runs {
            if run.end.is_some_and(|end| end <= horizon) {
                self.settled.push(run);
            } else {
                self.hot.push(run);
            }
        }
    }
}
