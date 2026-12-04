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
    ToolUse {
        id: String,
        bash: bool,
        last: bool,
    },
    ToolResult {
        id: String,
        background: Option<String>,
    },
    TaskDone {
        task: String,
    },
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

fn waited(start: i64, to: i64) -> bool {
    to - start >= TOOL_WAIT_MIN_MS
}

fn fresh(start: i64, to: i64, limit: i64) -> bool {
    to - start < limit
}

impl State {
    fn busy(&self, to: i64) -> bool {
        self.calls
            .values()
            .any(|(start, _)| fresh(*start, to, CALL_LIMIT_MS))
            || self
                .tasks
                .values()
                .any(|start| fresh(*start, to, BACKGROUND_LIMIT_MS))
    }

    fn idle_between(&self, from: i64, to: i64) -> bool {
        if to - from < IDLE_MIN_MS || self.busy(to) {
            return false;
        }
        self.ended || to - from > QUIET_IDLE_MS
    }

    fn close_if_idle(&mut self, out: &mut Segments, to: i64) {
        if self.idle_between(self.last, to)
            && let Some(start) = self.burst.take()
        {
            out.bursts.push(Segment {
                start,
                end: Some(self.last),
            });
        }
    }

    fn admit(&mut self, entry: &Entry) -> bool {
        if self.burst.is_none() && entry.mark != Mark::Activity {
            self.burst = Some(entry.at);
            self.ended = false;
            self.model_last = false;
        }
        self.burst.is_some()
    }

    fn note(&mut self, out: &mut Segments, entry: &Entry) {
        apply(self, out, entry);
        if entry.mark != Mark::Activity {
            self.model_last = entry.mark == Mark::Model;
        }
        self.last = self.last.max(entry.at);
        out.last = Some(self.last);
    }

    fn close_tail(&self, out: &mut Segments, now: i64) {
        let Some(start) = self.burst else {
            return;
        };
        out.bursts.push(Segment { start, end: None });
        out.in_flight = self.model_last && self.calls.is_empty();
        for (id, &(start, bash)) in &self.calls {
            if bash && fresh(start, now, CALL_LIMIT_MS) && waited(start, now) {
                out.waits.push(Segment { start, end: None });
                out.calls.push(Call {
                    id: id.clone(),
                    start,
                    end: None,
                });
            }
        }
        let open_tasks = self
            .tasks
            .iter()
            .filter(|(_, start)| fresh(**start, now, BACKGROUND_LIMIT_MS));
        for (task, &start) in open_tasks {
            let waited = waited(start, now);
            if waited {
                out.waits.push(Segment { start, end: None });
            }
            if let Some(call) = self.task_calls.get(task)
                && (waited || call.waited)
            {
                out.calls.push(Call {
                    id: call.id.clone(),
                    start: call.start,
                    end: None,
                });
            }
        }
    }

    fn tool_result(&mut self, out: &mut Segments, at: i64, id: &str, background: Option<&String>) {
        if self.finishing.as_deref() == Some(id) {
            self.finishing = None;
            self.ended = true;
        }
        let Some((start, true)) = self.calls.remove(id) else {
            return;
        };
        let waited = waited(start, at);
        if waited {
            out.waits.push(Segment {
                start,
                end: Some(at),
            });
        }
        let Some(task) = background else {
            if waited {
                out.calls.push(Call {
                    id: id.to_owned(),
                    start,
                    end: Some(at),
                });
            }
            return;
        };
        self.tasks.insert(task.clone(), at);
        self.task_calls.insert(
            task.clone(),
            TaskCall {
                id: id.to_owned(),
                start,
                waited,
            },
        );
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
        .filter(|(start, bash)| *bash && fresh(*start, now, CALL_LIMIT_MS))
        .map(|(start, _)| *start);
    let pending_tasks = state
        .tasks
        .values()
        .copied()
        .filter(|start| fresh(*start, now, BACKGROUND_LIMIT_MS));
    let oldest_pending = pending_calls.chain(pending_tasks).map(burst_start).min();
    Some(oldest_pending.map_or(newest, |start| start.min(newest)))
}

fn run(entries: &[Entry], now: i64) -> (Segments, State) {
    let mut sorted: Vec<&Entry> = entries.iter().collect();
    sorted.sort_by_key(|entry| entry.at);
    let mut state = State::default();
    let mut out = Segments::default();
    for entry in sorted {
        state.close_if_idle(&mut out, entry.at);
        if state.admit(entry) {
            state.note(&mut out, entry);
        }
    }
    state.close_if_idle(&mut out, now);
    state.close_tail(&mut out, now);
    finish(&mut out);
    (out, state)
}

fn finish(out: &mut Segments) {
    out.waits = union(std::mem::take(&mut out.waits));
    out.calls
        .sort_by(|a, b| (a.start, &a.id).cmp(&(b.start, &b.id)));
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
            state.tool_result(out, entry.at, id, background.as_ref())
        }
        Mark::Activity => {}
        Mark::TaskDone { task } => {
            state.ended = false;
            let Some(start) = state.tasks.remove(task) else {
                return;
            };
            let waited = waited(start, entry.at);
            if waited {
                out.waits.push(Segment {
                    start,
                    end: Some(entry.at),
                });
            }
            let Some(call) = state.task_calls.remove(task) else {
                return;
            };
            if waited || call.waited {
                out.calls.push(Call {
                    id: call.id,
                    start: call.start,
                    end: Some(entry.at),
                });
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
