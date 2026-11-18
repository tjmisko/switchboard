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

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Segments {
    pub bursts: Vec<Segment>,
    pub waits: Vec<Segment>,
    pub last: Option<i64>,
}

#[derive(Default)]
struct State {
    burst: Option<i64>,
    last: i64,
    ended: bool,
    finishing: Option<String>,
    calls: HashMap<String, (i64, bool)>,
    tasks: HashMap<String, i64>,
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
    let pending_calls = state.calls.values().map(|(start, _)| *start);
    let pending_tasks = state.tasks.values().copied();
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
        }
        apply(&mut state, &mut out.waits, entry);
        state.last = state.last.max(entry.at);
        out.last = Some(state.last);
    }
    let Some(start) = state.burst else {
        out.waits = union(out.waits);
        return (out, state);
    };
    if state.idle_between(state.last, now) {
        out.bursts.push(Segment { start, end: Some(state.last) });
        out.waits = union(out.waits);
        return (out, state);
    }
    out.bursts.push(Segment { start, end: None });
    let open_calls = state
        .calls
        .values()
        .filter(|(start, bash)| *bash && now - start < CALL_LIMIT_MS)
        .map(|(start, _)| *start);
    let open_tasks = state
        .tasks
        .values()
        .filter(|start| now - *start < BACKGROUND_LIMIT_MS)
        .copied();
    for start in open_calls.chain(open_tasks) {
        if now - start >= TOOL_WAIT_MIN_MS {
            out.waits.push(Segment { start, end: None });
        }
    }
    out.waits = union(out.waits);
    (out, state)
}

fn apply(state: &mut State, waits: &mut Vec<Segment>, entry: &Entry) {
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
            if let Some((start, _)) = call
                && bash
                && entry.at - start >= TOOL_WAIT_MIN_MS
            {
                waits.push(Segment { start, end: Some(entry.at) });
            }
            if state.finishing.as_ref() == Some(id) {
                state.finishing = None;
                state.ended = true;
            }
            if let Some(task) = background.as_ref().filter(|_| bash) {
                state.tasks.insert(task.clone(), entry.at);
            }
        }
        Mark::Activity => {}
        Mark::TaskDone { task } => {
            state.ended = false;
            if let Some(start) = state.tasks.remove(task)
                && entry.at - start >= TOOL_WAIT_MIN_MS
            {
                waits.push(Segment { start, end: Some(entry.at) });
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
