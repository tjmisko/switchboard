//! Splits a transcript's marks into segments of activity.

use std::collections::HashMap;

pub const TOOL_WAIT_MIN_MS: i64 = 30_000;
pub const QUIET_IDLE_MS: i64 = 10 * 60_000;
pub const IDLE_MIN_MS: i64 = 60_000;
pub const CALL_LIMIT_MS: i64 = 60 * 60_000;
pub const BACKGROUND_LIMIT_MS: i64 = 2 * 60 * 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    Inbound,
    Model,
    TurnEnd,
    ToolUse { id: String, bash: bool, last: bool },
    ToolResult { id: String, background: Option<String> },
    TaskDone { task: String },
    Activity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub at: i64,
    pub mark: Mark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub start: i64,
    pub end: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub id: String,
    pub start: i64,
    pub end: Option<i64>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Segments {
    pub bursts: Vec<Segment>,
    pub waits: Vec<Segment>,
    pub calls: Vec<Call>,
    pub last: Option<i64>,
    pub in_flight: bool,
}

#[derive(Default)]
struct State {
    burst: Option<i64>,
    last: i64,
    ended: bool,
    model_last: bool,
    finishing: Option<String>,
    calls: HashMap<String, (i64, bool)>,
    tasks: HashMap<String, i64>,
    task_calls: HashMap<String, TaskCall>,
}

struct TaskCall {
    id: String,
    start: i64,
    waited: bool,
}

impl State {
    fn busy(&self, to: i64) -> bool {
        self.calls.values().any(|(start, _)| to - start < CALL_LIMIT_MS)
            || self.tasks.values().any(|start| to - start < BACKGROUND_LIMIT_MS)
    }

    fn idle_between(&self, from: i64, to: i64) -> bool {
        if to - from < IDLE_MIN_MS || self.busy(to) {
            return false;
        }
        self.ended || to - from > QUIET_IDLE_MS
    }
}

pub fn segment(entries: &[Entry], now: i64) -> Segments {
    run(entries, now).0
}

pub fn keep_from(entries: &[Entry], now: i64) -> Option<i64> {
    let (segments, state) = run(entries, now);
    let newest = segments.bursts.last()?.start;
    let burst_start = |at: i64| {
        let index = segments.bursts.partition_point(|burst| burst.start <= at);
        segments.bursts[index.saturating_sub(1)].start
    };
    let pending_calls = state
        .calls
        .values()
        .filter(|(start, bash)| *bash && now - start < CALL_LIMIT_MS)
        .map(|(start, _)| *start);
    let pending_tasks = state.tasks.values().copied().filter(|start| now - start < BACKGROUND_LIMIT_MS);
    let oldest_pending = pending_calls.chain(pending_tasks).map(burst_start).min();
    Some(oldest_pending.map_or(newest, |start| start.min(newest)))
}

fn run(entries: &[Entry], now: i64) -> (Segments, State) {
    let mut sorted: Vec<&Entry> = entries.iter().collect();
    sorted.sort_by_key(|entry| entry.at);
    let mut state = State::default();
    let mut out = Segments::default();
    for entry in sorted {
        if let Some(start) = state.burst
            && state.idle_between(state.last, entry.at)
        {
            out.bursts.push(Segment { start, end: Some(state.last) });
            state.burst = None;
        }
        if state.burst.is_none() && entry.mark == Mark::Activity {
            continue;
        }
        if state.burst.is_none() {
            state.burst = Some(entry.at);
            state.ended = false;
            state.model_last = false;
        }
        apply(&mut state, &mut out, entry);
        if entry.mark != Mark::Activity {
            state.model_last = entry.mark == Mark::Model;
        }
        state.last = state.last.max(entry.at);
        out.last = Some(state.last);
    }
    let Some(start) = state.burst else {
        finish(&mut out);
        return (out, state);
    };
    if state.idle_between(state.last, now) {
        out.bursts.push(Segment { start, end: Some(state.last) });
        finish(&mut out);
        return (out, state);
    }
    out.bursts.push(Segment { start, end: None });
    out.in_flight = state.model_last && state.calls.is_empty();
    let open_calls = state
        .calls
        .iter()
        .filter(|(_, (start, bash))| *bash && now - start < CALL_LIMIT_MS)
        .map(|(id, (start, _))| (id.clone(), *start));
    let open_tasks = state
        .tasks
        .iter()
        .filter(|(_, start)| now - **start < BACKGROUND_LIMIT_MS)
        .map(|(task, start)| (task, *start));
    for (_, start) in open_calls.clone() {
        if now - start >= TOOL_WAIT_MIN_MS {
            out.waits.push(Segment { start, end: None });
        }
    }
    for (id, start) in open_calls {
        if now - start >= TOOL_WAIT_MIN_MS {
            out.calls.push(Call { id, start, end: None });
        }
    }
    for (task, start) in open_tasks {
        let waited = now - start >= TOOL_WAIT_MIN_MS;
        if waited {
            out.waits.push(Segment { start, end: None });
        }
        let Some(call) = state.task_calls.get(task) else {
            continue;
        };
        if waited || call.waited {
            out.calls.push(Call { id: call.id.clone(), start: call.start, end: None });
        }
    }
    finish(&mut out);
    (out, state)
}

fn finish(out: &mut Segments) {
    out.waits = union(std::mem::take(&mut out.waits));
    out.calls.sort_by(|a, b| (a.start, &a.id).cmp(&(b.start, &b.id)));
}

fn apply(state: &mut State, out: &mut Segments, entry: &Entry) {
    match &entry.mark {
        Mark::Inbound | Mark::Model => state.ended = false,
        Mark::TurnEnd => state.ended = true,
        Mark::ToolUse { id, bash, last } => {
            state.ended = false;
            state.calls.insert(id.clone(), (entry.at, *bash));
            if *last {
                state.finishing = Some(id.clone());
            }
        }
        Mark::ToolResult { id, background } => {
            let call = state.calls.remove(id);
            let bash = call.is_some_and(|(_, bash)| bash);
            let waited = call.is_some_and(|(start, _)| bash && entry.at - start >= TOOL_WAIT_MIN_MS);
            if let Some((start, _)) = call
                && waited
            {
                out.waits.push(Segment { start, end: Some(entry.at) });
            }
            if state.finishing.as_ref() == Some(id) {
                state.finishing = None;
                state.ended = true;
            }
            if let Some(task) = background.as_ref().filter(|_| bash) {
                state.tasks.insert(task.clone(), entry.at);
                if let Some((start, _)) = call {
                    state.task_calls.insert(task.clone(), TaskCall { id: id.clone(), start, waited });
                }
            } else if let Some((start, _)) = call
                && waited
            {
                out.calls.push(Call { id: id.clone(), start, end: Some(entry.at) });
            }
        }
        Mark::Activity => {}
        Mark::TaskDone { task } => {
            state.ended = false;
            let Some(start) = state.tasks.remove(task) else {
                return;
            };
            let waited = entry.at - start >= TOOL_WAIT_MIN_MS;
            if waited {
                out.waits.push(Segment { start, end: Some(entry.at) });
            }
            let Some(call) = state.task_calls.remove(task) else {
                return;
            };
            if waited || call.waited {
                out.calls.push(Call { id: call.id, start: call.start, end: Some(entry.at) });
            }
        }
    }
}

fn union(mut waits: Vec<Segment>) -> Vec<Segment> {
    waits.sort_by_key(|wait| wait.start);
    let mut out: Vec<Segment> = Vec::new();
    for wait in waits {
        let Some(last) = out.last_mut() else {
            out.push(wait);
            continue;
        };
        let Some(end) = last.end else {
            continue;
        };
        if wait.start > end {
            out.push(wait);
            continue;
        }
        last.end = wait.end.map(|other| other.max(end));
    }
    out
}
