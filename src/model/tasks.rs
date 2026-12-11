//! Background tasks (shells, servers, declared services) started by an agent
//!
//! Useful and reliable agent status requires discriminating between useful work
//! (agent has run the compiler, and is waiting for it, so status "working" more
//! approriate than "idle" because no operator intervention is required) and
//! background tasks (agent has started a development server, which may still
//! be running even after the agent has ceased working).

use crate::model::commands;
use crate::model::events::{SourceTask, TaskDeclared, TreeDiff};
use crate::process::ProcessKey;
use std::collections::{HashMap, HashSet};

pub const TASK_EXPIRE_MS: i64 = 2 * 60 * 60 * 1000;
const BIND_BEFORE_MS: i64 = 1000;
const BIND_AFTER_MS: i64 = 2000;
const ENDED_KEPT: usize = 64;
const OBSERVED_CAP: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TaskKind {
    Agent,
    Process,
    Timer,
    External,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Origin {
    Declared,
    Observed,
    Both,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EndReason {
    Exited,
    Withdrawn,
    Expired,
    OwnerGone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    Service,
    Work,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Signal {
    Override,
    Declared,
    Listening,
    Classifier,
    Default,
    Kind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProcessOrigin {
    Runner,
    Tool,
    Direct,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TaskId {
    Harness(String),
    Process(ProcessKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Candidate {
    Working,
    Attention,
    Delegating,
    Waiting,
    Scheduled,
    Idle,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Decided {
    Asking,
    Turn,
    Agent(TaskId),
    Work(TaskId, Signal),
    Timer(TaskId),
    NoWake(TaskId),
    NoWork,
    NoTasks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServiceState {
    Starting,
    Ready,
    Stopping,
    Exited,
    Failed,
}

impl ServiceState {
    pub fn name(self) -> &'static str {
        match self {
            ServiceState::Starting => "starting",
            ServiceState::Ready => "ready",
            ServiceState::Stopping => "stopping",
            ServiceState::Exited => "exited",
            ServiceState::Failed => "failed",
        }
    }

    fn over(self) -> bool {
        matches!(self, ServiceState::Exited | ServiceState::Failed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub source: String,
    pub name: String,
    pub port: Option<u16>,
    pub state: ServiceState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub kind: &'static str,
    pub command: Option<String>,
    pub since: i64,
    pub service: Option<Service>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Classifier {
    pub server: Vec<String>,
    pub work: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Task {
    pub id: TaskId,
    pub kind: TaskKind,
    pub command: Option<String>,
    pub origin: Origin,
    pub pid: Option<ProcessKey>,
    pub start: i64,
    pub end: Option<(i64, EndReason)>,
    pub role: Option<Role>,
    pub turn: i64,
    pub listed: bool,
    pub evident: bool,
    pub listened: bool,
    pub service: Option<Service>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Observed {
    pub ppid: i32,
    pub start: i64,
    pub command: Option<String>,
    pub origin: ProcessOrigin,
    pub listening: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Tasks {
    tasks: Vec<Task>,
    observed: HashMap<ProcessKey, Observed>,
    full_seen: HashSet<ProcessKey>,
    in_turn: bool,
    swept: bool,
    turn_start: i64,
    turn_interrupted: Option<i64>,
    first_turn: Option<i64>,
}

impl Tasks {
    pub fn tasks(&self) -> &[Task] {
        &self.tasks
    }

    pub fn task(&self, id: &TaskId) -> Option<&Task> {
        self.tasks.iter().find(|task| &task.id == id)
    }

    pub fn in_turn(&self) -> bool {
        self.in_turn
    }

    pub fn observed_processes(&self) -> impl Iterator<Item = (&ProcessKey, &Observed)> {
        self.observed.iter()
    }

    pub fn adopt_tree(&mut self, from: &mut Tasks) {
        self.observed = std::mem::take(&mut from.observed);
        self.full_seen = std::mem::take(&mut from.full_seen);
    }

    pub fn turn_started(&mut self, at: i64) {
        self.start_turn(at, true);
    }

    pub fn turn_resumed(&mut self, at: i64) {
        self.start_turn(at, false);
    }

    fn start_turn(&mut self, at: i64, prompted: bool) {
        if self.in_turn && !prompted {
            return;
        }
        self.turn_interrupted = self.in_turn.then_some(self.turn_start);
        if !self.swept {
            self.close_turn();
        }
        self.in_turn = true;
        self.swept = false;
        self.turn_start = at;
        self.first_turn.get_or_insert(at);
    }

    pub fn turn_ended(&mut self, _at: i64, hint: bool) {
        self.in_turn = false;
        if hint {
            return;
        }
        self.close_turn();
    }

    fn close_turn(&mut self) {
        self.in_turn = false;
        self.swept = true;
        self.bind();
        if self.first_turn.is_none() {
            return;
        }
        let mut found: Vec<(ProcessKey, Observed)> = self
            .observed
            .iter()
            .filter(|(key, process)| {
                self.owned(process)
                    && process.start >= self.turn_start
                    && self.root(process)
                    && !self.tasks.iter().any(|task| task.pid == Some(**key))
            })
            .map(|(key, process)| (*key, process.clone()))
            .collect();
        found.sort_by_key(|(key, process)| (process.start, key.pid));
        for (key, process) in found {
            self.tasks.push(Task {
                id: TaskId::Process(key),
                kind: TaskKind::Process,
                command: process.command,
                origin: Origin::Observed,
                pid: Some(key),
                start: process.start,
                end: None,
                role: None,
                turn: self.turn_start,
                listed: false,
                evident: false,
                listened: false,
                service: None,
            });
        }
        self.remember_listening();
    }

    pub fn declared(&mut self, declared: &TaskDeclared) {
        self.declare(declared, true);
    }

    fn declare(&mut self, declared: &TaskDeclared, evident: bool) {
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == declared.id) {
            task.evident |= evident;
            task.start = task.start.min(declared.start);
            if task.command.is_none() {
                task.command.clone_from(&declared.command);
            }
            if task.role.is_none() {
                task.role = declared.role;
            }
            self.bind();
            return;
        }
        let timer = declared.kind == TaskKind::Process
            && declared.command.as_deref().is_some_and(commands::timer);
        let turn = if self.first_turn.is_some() && declared.start >= self.turn_start {
            self.turn_start
        } else {
            declared.start
        };
        self.tasks.push(Task {
            id: declared.id.clone(),
            kind: if timer {
                TaskKind::Timer
            } else {
                declared.kind
            },
            command: declared.command.clone(),
            origin: Origin::Declared,
            pid: None,
            start: declared.start,
            end: None,
            role: declared.role,
            turn,
            listed: false,
            evident,
            listened: false,
            service: None,
        });
        self.bind();
        self.remember_listening();
    }

    pub fn ended(&mut self, id: &TaskId, reason: EndReason, at: i64) {
        let Some(task) = self
            .tasks
            .iter_mut()
            .find(|task| &task.id == id && task.end.is_none())
        else {
            return;
        };
        task.end = Some((at.max(task.start), reason));
        self.trim();
    }

    pub fn snapshot(&mut self, listed: &[TaskDeclared], at: i64) {
        let declared =
            |task: &Task| matches!(task.id, TaskId::Harness(_)) && task.service.is_none();
        for task in self
            .tasks
            .iter_mut()
            .filter(|task| task.end.is_none() && declared(task))
        {
            if listed.iter().any(|declared| declared.id == task.id) {
                continue;
            }
            task.end = Some((at.max(task.start), EndReason::Withdrawn));
        }
        for declared in listed {
            self.declare(declared, false);
            if let Some(task) = self.tasks.iter_mut().find(|task| task.id == declared.id) {
                task.listed = true;
            }
        }
        self.trim();
    }

    pub fn source(&mut self, source: &str, listed: &[SourceTask], at: i64) {
        let id = |entry: &SourceTask| TaskId::Harness(format!("{source}:{}", entry.id));
        let service = |entry: &SourceTask| Service {
            source: source.to_owned(),
            name: entry.name.clone(),
            port: entry.port,
            state: entry.state,
        };
        let mine = |task: &Task| task.service.as_ref().is_some_and(|s| s.source == source);
        for task in self
            .tasks
            .iter_mut()
            .filter(|task| task.end.is_none() && mine(task))
        {
            let Some(entry) = listed.iter().find(|entry| id(entry) == task.id) else {
                task.end = Some((at.max(task.start), EndReason::Withdrawn));
                continue;
            };
            if entry.state.over() {
                task.end = Some((at.max(task.start), EndReason::Exited));
                continue;
            }
            task.service = Some(service(entry));
            task.role = Some(entry.role);
        }
        for entry in listed.iter().filter(|entry| !entry.state.over()) {
            if self
                .tasks
                .iter()
                .any(|task| task.end.is_none() && task.id == id(entry))
            {
                continue;
            }
            self.tasks.push(Task {
                id: id(entry),
                kind: TaskKind::Process,
                command: entry.command.clone(),
                origin: Origin::Declared,
                pid: None,
                start: entry.start,
                end: None,
                role: Some(entry.role),
                turn: entry.start,
                listed: false,
                evident: true,
                listened: false,
                service: Some(service(entry)),
            });
        }
        self.trim();
    }

    pub fn observed(&mut self, diff: &TreeDiff, at: i64) {
        let mut ended: HashSet<ProcessKey> = diff.ended.iter().copied().collect();
        if !diff.full {
            self.full_seen.clear();
        } else {
            self.full_seen.extend(diff.started.iter().map(|d| d.key));
            if !diff.more {
                let seen = std::mem::take(&mut self.full_seen);
                ended.extend(
                    self.observed
                        .keys()
                        .filter(|key| !seen.contains(key))
                        .copied(),
                );
            }
        }
        for descendant in &diff.started {
            if self.observed.len() >= OBSERVED_CAP && !self.observed.contains_key(&descendant.key) {
                continue;
            }
            self.observed.insert(
                descendant.key,
                Observed {
                    ppid: descendant.ppid,
                    start: descendant.start,
                    command: descendant.command.clone(),
                    origin: descendant.origin,
                    listening: descendant.listening,
                },
            );
        }
        for key in &diff.listening {
            if let Some(process) = self.observed.get_mut(key) {
                process.listening = true;
            }
        }
        self.remember_listening();
        for key in &ended {
            self.observed.remove(key);
        }
        for task in self.tasks.iter_mut().filter(|task| task.end.is_none()) {
            if task.pid.is_some_and(|pid| ended.contains(&pid)) {
                task.end = Some((at.max(task.start), EndReason::Exited));
            }
        }
        self.bind();
        self.remember_listening();
        self.trim();
    }

    pub fn expire(&mut self, at: i64) {
        for task in self
            .tasks
            .iter_mut()
            .filter(|task| task.end.is_none() && task.pid.is_none() && task.service.is_none())
        {
            if at.saturating_sub(task.start) < TASK_EXPIRE_MS {
                continue;
            }
            task.end = Some((
                task.start.saturating_add(TASK_EXPIRE_MS),
                EndReason::Expired,
            ));
        }
        self.trim();
    }

    pub fn close(&mut self, at: i64) {
        self.in_turn = false;
        for task in self.tasks.iter_mut().filter(|task| task.end.is_none()) {
            task.end = Some((at.max(task.start), EndReason::OwnerGone));
        }
        self.trim();
    }

    pub fn infrastructure(&self, key: &ProcessKey) -> bool {
        let Some(process) = self.observed.get(key) else {
            return false;
        };
        match process.origin {
            ProcessOrigin::Direct => true,
            ProcessOrigin::Unknown => self.first_turn.is_none_or(|first| process.start < first),
            ProcessOrigin::Runner | ProcessOrigin::Tool => false,
        }
    }

    pub fn role(&self, task: &Task, classifier: &Classifier) -> (Role, Signal) {
        if task.kind == TaskKind::Agent {
            return (Role::Work, Signal::Kind);
        }
        if let Some(command) = &task.command {
            if commands::listed(command, &classifier.work) {
                return (Role::Work, Signal::Override);
            }
            if commands::listed(command, &classifier.server) {
                return (Role::Service, Signal::Override);
            }
        }
        if let Some(role) = task.role {
            return (role, Signal::Declared);
        }
        if task.kind == TaskKind::External {
            return (Role::Work, Signal::Kind);
        }
        if task.listened || task.pid.is_some_and(|pid| self.subtree_listens(pid)) {
            return (Role::Service, Signal::Listening);
        }
        if task
            .command
            .as_deref()
            .is_some_and(|command| commands::server(command, &[], &[]))
        {
            return (Role::Service, Signal::Classifier);
        }
        (Role::Work, Signal::Default)
    }

    pub fn status_candidate(
        &self,
        asking: bool,
        wakes: bool,
        classifier: &Classifier,
    ) -> (Candidate, Decided) {
        if asking {
            return (Candidate::Attention, Decided::Asking);
        }
        if self.in_turn {
            return (Candidate::Working, Decided::Turn);
        }
        self.between_turns(None, wakes, classifier)
    }

    pub fn between_turns(
        &self,
        at: Option<i64>,
        wakes: bool,
        classifier: &Classifier,
    ) -> (Candidate, Decided) {
        let mut open = self
            .tasks
            .iter()
            .filter(|task| Self::open_at(task, at))
            .peekable();
        if open.peek().is_none() {
            return (Candidate::Idle, Decided::NoTasks);
        }
        if let Some(task) = open
            .clone()
            .find(|task| task.kind == TaskKind::Agent && task.evident)
        {
            return (Candidate::Delegating, Decided::Agent(task.id.clone()));
        }
        let work = open
            .clone()
            .filter(|task| task.kind == TaskKind::Process)
            .find_map(|task| match self.role(task, classifier) {
                (Role::Work, signal) => Some(Decided::Work(task.id.clone(), signal)),
                (Role::Service, _) => None,
            });
        let waiting = work.or_else(|| {
            open.find(|task| task.kind == TaskKind::Timer)
                .map(|task| Decided::Timer(task.id.clone()))
        });
        match waiting {
            None => (Candidate::Idle, Decided::NoWork),
            Some(Decided::Work(id, _) | Decided::Timer(id)) if !wakes => {
                (Candidate::Idle, Decided::NoWake(id))
            }
            Some(decided @ Decided::Timer(_)) => (Candidate::Scheduled, decided),
            Some(decided) => (Candidate::Waiting, decided),
        }
    }

    pub fn held(&self, classifier: &Classifier, services: bool) -> Vec<Held> {
        let mut held: Vec<&Task> = self
            .tasks
            .iter()
            .filter(|task| task.end.is_none())
            .filter(|task| match task.kind {
                TaskKind::Timer => !services,
                TaskKind::Process => (self.role(task, classifier).0 == Role::Service) == services,
                TaskKind::Agent | TaskKind::External => false,
            })
            .collect();
        held.sort_by_key(|task| task.start);
        held.into_iter()
            .map(|task| Held {
                kind: if task.kind == TaskKind::Timer {
                    "timer"
                } else {
                    "process"
                },
                command: task.command.clone(),
                since: task.start,
                service: task.service.clone(),
            })
            .collect()
    }

    pub fn open_at(task: &Task, at: Option<i64>) -> bool {
        match at {
            None => task.end.is_none(),
            Some(at) => task.start <= at && task.end.is_none_or(|(end, _)| end > at),
        }
    }

    fn owned(&self, process: &Observed) -> bool {
        match process.origin {
            ProcessOrigin::Runner | ProcessOrigin::Tool => true,
            ProcessOrigin::Unknown => self.first_turn.is_some_and(|first| process.start >= first),
            ProcessOrigin::Direct => false,
        }
    }

    fn root(&self, process: &Observed) -> bool {
        !self
            .observed
            .iter()
            .any(|(key, parent)| key.pid == process.ppid && self.owned(parent))
    }

    fn subtree_listens(&self, pid: ProcessKey) -> bool {
        let Some(root) = self.observed.get(&pid) else {
            return false;
        };
        if root.listening {
            return true;
        }
        let mut pids = vec![pid.pid];
        let mut seen: HashSet<ProcessKey> = HashSet::from([pid]);
        while let Some(parent) = pids.pop() {
            for (key, process) in &self.observed {
                if process.ppid != parent || !seen.insert(*key) {
                    continue;
                }
                if process.listening {
                    return true;
                }
                pids.push(key.pid);
            }
        }
        false
    }

    fn remember_listening(&mut self) {
        let found: Vec<ProcessKey> = self
            .tasks
            .iter()
            .filter(|task| task.end.is_none() && !task.listened)
            .filter_map(|task| task.pid)
            .filter(|pid| self.subtree_listens(*pid))
            .collect();
        for task in self
            .tasks
            .iter_mut()
            .filter(|task| task.pid.is_some_and(|pid| found.contains(&pid)))
        {
            task.listened = true;
        }
    }

    fn bind(&mut self) {
        let mut merged: Vec<ProcessKey> = Vec::new();
        for i in 0..self.tasks.len() {
            let task = &self.tasks[i];
            if task.end.is_some()
                || task.pid.is_some()
                || task.origin != Origin::Declared
                || task.service.is_some()
            {
                continue;
            }
            let Some(command) = task.command.as_deref() else {
                continue;
            };
            let low = task.turn.saturating_sub(BIND_BEFORE_MS);
            let high = task.start.saturating_add(BIND_AFTER_MS);
            let found =
                self.observed
                    .iter()
                    .filter(|(key, process)| {
                        self.owned(process)
                            && process.command.as_deref() == Some(command)
                            && ((low..=high).contains(&process.start) || self.carried(**key))
                            && self.root(process)
                            && !self.tasks.iter().any(|task| {
                                task.origin != Origin::Observed && task.pid == Some(**key)
                            })
                    })
                    .max_by_key(|(key, process)| (process.start, key.pid))
                    .map(|(key, _)| *key);
            let Some(key) = found else {
                continue;
            };
            let task = &mut self.tasks[i];
            task.pid = Some(key);
            task.origin = Origin::Both;
            merged.push(key);
        }
        if merged.is_empty() {
            return;
        }
        self.tasks.retain(|task| {
            !(task.origin == Origin::Observed
                && task.end.is_none()
                && task.pid.is_some_and(|pid| merged.contains(&pid)))
        });
    }

    /// `carried` returns `true` when the process started in the previous turn,
    /// that turn was cut off by a new prompt, and the process is still running.
    ///
    /// A turn runs from one user prompt to the agent's reply. Binding pairs a task
    /// the agent declares (a shell it moved to the background) with the process we
    /// observed for it, so the task ends when the process exits. Normally the process
    /// must start in the turn that declares it. But if the user sends a prompt while
    /// a shell runs and the agent then backgrounds it, the declaration lands in the
    /// new turn and the process started in the old one. Without this, that task never
    /// binds and the session shows as waiting until the task expires. @tjm
    fn carried(&self, key: ProcessKey) -> bool {
        let Some(turn) = self.turn_interrupted else {
            return false;
        };
        self.tasks.iter().any(|task| {
            task.origin == Origin::Observed
                && task.end.is_none()
                && task.pid == Some(key)
                && task.turn == turn
        })
    }

    fn trim(&mut self) {
        let mut excess = self
            .tasks
            .iter()
            .filter(|task| task.end.is_some())
            .count()
            .saturating_sub(ENDED_KEPT);
        if excess == 0 {
            return;
        }
        self.tasks.retain(|task| {
            if excess == 0 || task.end.is_none() {
                return true;
            }
            excess -= 1;
            false
        });
    }
}
