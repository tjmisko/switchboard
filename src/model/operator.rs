//! The operator state machine: contexts, switches and recovery.

use crate::federation::RemoteKey;
use crate::model::agents::AgentKey;
use crate::model::events::Focus;
use std::collections::HashMap;
use std::path::PathBuf;

pub const RULES: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OperatorRules {
    pub switch_engage_ms: i64,
    pub excursion_limit_ms: i64,
    pub switch_recovery_ms: i64,
    pub away_after_ms: i64,
    pub utc_offset_ms: i64,
}

impl Default for OperatorRules {
    fn default() -> Self {
        Self {
            switch_engage_ms: 2_000,
            excursion_limit_ms: 600_000,
            switch_recovery_ms: 60_000,
            away_after_ms: 120_000,
            utc_offset_ms: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Who {
    Local(AgentKey),
    Remote(RemoteKey),
}

impl Who {
    pub fn of(focus: &Focus) -> Option<Who> {
        match focus {
            Focus::None => None,
            Focus::Local(key) => Some(Who::Local(*key)),
            Focus::Remote(key) => Some(Who::Remote(key.clone())),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ctx {
    Session(Who),
    Project(PathBuf),
    Elsewhere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Session,
    Project,
    Resumed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub who: Who,
    pub session: Option<String>,
    pub project: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorInput {
    AgentFocus(Focus),
    Window { pid: i32, project: Option<PathBuf> },
    ReaderAttach { pid: i32, session: Option<String> },
    ReaderDetach { pid: i32 },
    Input { active: bool },
    Submit(Who),
    Directory(Vec<Known>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperatorRow {
    Context {
        start: i64,
        end: i64,
        ctx: Ctx,
    },
    Switch {
        at: i64,
        from: Ctx,
        to: Ctx,
        reason: Reason,
    },
    Recovery {
        start: i64,
        end: i64,
    },
    Away {
        start: i64,
        end: i64,
    },
}

#[derive(Debug, Clone)]
struct Visit {
    ctx: Ctx,
    start: i64,
    engaged: bool,
}

#[derive(Debug, Clone)]
struct Anchor {
    ctx: Ctx,
    last: i64,
}

#[derive(Debug, Clone)]
struct Recovery {
    start: i64,
    target: Ctx,
    deadline: i64,
}

#[derive(Debug, Clone)]
pub struct Operator {
    rules: OperatorRules,
    clock: i64,
    agent_focus: Option<Who>,
    window: Option<(i32, Option<PathBuf>)>,
    readers: HashMap<i32, String>,
    sessions: HashMap<String, Who>,
    projects: HashMap<Who, PathBuf>,
    visit: Option<Visit>,
    anchor: Option<Anchor>,
    recovery: Option<Recovery>,
    idle_since: Option<i64>,
}

impl Default for Operator {
    fn default() -> Self {
        Self::new(OperatorRules::default())
    }
}

impl Operator {
    pub fn new(rules: OperatorRules) -> Self {
        Self {
            rules,
            clock: i64::MIN,
            agent_focus: None,
            window: None,
            readers: HashMap::new(),
            sessions: HashMap::new(),
            projects: HashMap::new(),
            visit: None,
            anchor: None,
            recovery: None,
            idle_since: None,
        }
    }

    pub fn step(&mut self, at: i64, input: OperatorInput, out: &mut Vec<OperatorRow>) {
        let stamped = at;
        let at = self.advance(at);
        self.settle(at, out);
        match input {
            OperatorInput::Input { active } => return self.input(stamped, at, active, out),
            OperatorInput::Submit(who) => return self.submit(at, &who, out),
            OperatorInput::AgentFocus(focus) => {
                self.agent_focus = Who::of(&focus);
                if self.agent_focus.is_some() {
                    self.window = None;
                }
            }
            OperatorInput::Window { pid, project } => self.window = Some((pid, project)),
            OperatorInput::ReaderAttach {
                pid,
                session: Some(session),
            } => {
                self.readers.insert(pid, session);
            }
            OperatorInput::ReaderAttach { pid, session: None }
            | OperatorInput::ReaderDetach { pid } => {
                self.readers.remove(&pid);
            }
            OperatorInput::Directory(known) => self.learn(known),
        }
        self.follow(at, out);
    }

    pub fn tick(&mut self, now: i64, out: &mut Vec<OperatorRow>) {
        let now = self.advance(now);
        self.settle(now, out);
    }

    pub fn open_tail(&self, now: i64) -> Vec<OperatorRow> {
        let mut settled = self.clone();
        let mut rows = Vec::new();
        settled.tick(now, &mut rows);
        let now = settled.clock;
        if let Some(visit) = settled.visit.as_ref().filter(|visit| visit.engaged) {
            rows.push(OperatorRow::Context {
                start: visit.start,
                end: now,
                ctx: visit.ctx.clone(),
            });
        }
        if let Some(recovery) = &settled.recovery {
            rows.push(OperatorRow::Recovery {
                start: recovery.start,
                end: now,
            });
        }
        if let Some(since) = settled.idle_since {
            let start = since + settled.rules.away_after_ms;
            if now > start {
                rows.push(OperatorRow::Away { start, end: now });
            }
        }
        rows
    }

    fn advance(&mut self, at: i64) -> i64 {
        self.clock = self.clock.max(at);
        self.clock
    }

    fn learn(&mut self, known: Vec<Known>) {
        self.sessions.clear();
        self.projects.clear();
        for entry in known {
            if let Some(session) = entry.session {
                self.sessions.insert(session, entry.who.clone());
            }
            if let Some(project) = entry.project {
                self.projects.insert(entry.who, project);
            }
        }
    }

    fn settle(&mut self, at: i64, out: &mut Vec<OperatorRow>) {
        let pending = self
            .visit
            .as_ref()
            .is_some_and(|visit| !visit.engaged && at - visit.start >= self.rules.switch_engage_ms);
        if pending {
            self.engage_visit(out);
        }
        if let Some(recovery) = self.recovery.take_if(|recovery| recovery.deadline <= at) {
            close_recovery(&recovery, recovery.deadline, out);
        }
    }

    fn input(&mut self, stamped: i64, at: i64, active: bool, out: &mut Vec<OperatorRow>) {
        if !active {
            self.idle_since.get_or_insert(stamped);
            return;
        }
        if let Some(since) = self.idle_since.take() {
            let start = since + self.rules.away_after_ms;
            if at > start {
                out.push(OperatorRow::Away { start, end: at });
            }
        }
        self.engage_visit(out);
    }

    fn submit(&mut self, at: i64, who: &Who, out: &mut Vec<OperatorRow>) {
        if self
            .visit
            .as_ref()
            .is_some_and(|visit| matches!(&visit.ctx, Ctx::Session(w) if w == who))
        {
            self.engage_visit(out);
        }
        if let Some(recovery) = self
            .recovery
            .take_if(|r| matches!(&r.target, Ctx::Session(w) if w == who))
        {
            close_recovery(&recovery, at, out);
        }
    }

    fn context(&self) -> Ctx {
        if let Some(who) = &self.agent_focus {
            return Ctx::Session(who.clone());
        }
        let Some((pid, project)) = &self.window else {
            return Ctx::Elsewhere;
        };
        if let Some(who) = self
            .readers
            .get(pid)
            .and_then(|session| self.sessions.get(session))
        {
            return Ctx::Session(who.clone());
        }
        match project {
            Some(path) => Ctx::Project(path.clone()),
            None => Ctx::Elsewhere,
        }
    }

    fn follow(&mut self, at: i64, out: &mut Vec<OperatorRow>) {
        let ctx = self.context();
        if self.visit.as_ref().is_some_and(|visit| visit.ctx == ctx) {
            return;
        }
        self.close_visit(at, out);
        self.visit = Some(Visit {
            ctx,
            start: at,
            engaged: false,
        });
    }

    fn close_visit(&mut self, at: i64, out: &mut Vec<OperatorRow>) {
        let Some(visit) = self.visit.take() else {
            return;
        };
        let touches = self
            .anchor
            .as_ref()
            .is_some_and(|anchor| self.compatible(&anchor.ctx, &visit.ctx));
        if let Some(anchor) = self.anchor.as_mut().filter(|_| touches) {
            anchor.last = at;
        }
        if visit.engaged {
            out.push(OperatorRow::Context {
                start: visit.start,
                end: at,
                ctx: visit.ctx,
            });
        }
    }

    fn engage_visit(&mut self, out: &mut Vec<OperatorRow>) {
        let Some(visit) = self.visit.as_mut().filter(|visit| !visit.engaged) else {
            return;
        };
        visit.engaged = true;
        let (ctx, start) = (visit.ctx.clone(), visit.start);
        self.engage(ctx, start, out);
    }

    fn engage(&mut self, ctx: Ctx, start: i64, out: &mut Vec<OperatorRow>) {
        if ctx == Ctx::Elsewhere {
            return;
        }
        let anchor = self
            .anchor
            .take()
            .filter(|anchor| self.same_day(anchor.last, start));
        let Some(anchor) = anchor else {
            self.anchor = Some(Anchor { ctx, last: start });
            return;
        };
        if !self.compatible(&anchor.ctx, &ctx) {
            let reason = if matches!(ctx, Ctx::Session(_)) {
                Reason::Session
            } else {
                Reason::Project
            };
            self.anchor = Some(Anchor {
                ctx: ctx.clone(),
                last: start,
            });
            return self.switch(start, anchor.ctx, ctx, reason, out);
        }
        let narrows = matches!(anchor.ctx, Ctx::Project(_)) && matches!(ctx, Ctx::Session(_));
        let resumed = start - anchor.last > self.rules.excursion_limit_ms;
        let from = anchor.ctx.clone();
        let kept = if narrows { ctx.clone() } else { anchor.ctx };
        self.anchor = Some(Anchor {
            ctx: kept,
            last: anchor.last,
        });
        if resumed {
            self.switch(start, from, ctx, Reason::Resumed, out);
        }
    }

    fn switch(&mut self, at: i64, from: Ctx, to: Ctx, reason: Reason, out: &mut Vec<OperatorRow>) {
        out.push(OperatorRow::Switch {
            at,
            from,
            to: to.clone(),
            reason,
        });
        if let Some(earlier) = self.recovery.take() {
            close_recovery(&earlier, earlier.deadline.min(at), out);
        }
        let deadline = at + self.rules.switch_recovery_ms;
        self.recovery = Some(Recovery {
            start: at,
            target: to,
            deadline,
        });
    }

    // The offset is fixed per run, so a DST shift inside a day is ignored.
    fn same_day(&self, a: i64, b: i64) -> bool {
        let day = |at: i64| (at + self.rules.utc_offset_ms).div_euclid(86_400_000);
        day(a) == day(b)
    }

    fn compatible(&self, a: &Ctx, b: &Ctx) -> bool {
        match (a, b) {
            (Ctx::Session(x), Ctx::Session(y)) => x == y,
            (Ctx::Project(p), Ctx::Project(q)) => p == q,
            (Ctx::Session(who), Ctx::Project(path)) | (Ctx::Project(path), Ctx::Session(who)) => {
                self.projects
                    .get(who)
                    .is_some_and(|cwd| cwd.starts_with(path))
            }
            _ => false,
        }
    }
}

fn close_recovery(recovery: &Recovery, end: i64, out: &mut Vec<OperatorRow>) {
    if end > recovery.start {
        out.push(OperatorRow::Recovery {
            start: recovery.start,
            end,
        });
    }
}

#[cfg(test)]
#[path = "operator_tests.rs"]
mod tests;
