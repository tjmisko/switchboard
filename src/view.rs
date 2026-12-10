//! Builds the timeline envelope served by `/api/timeline`.

use crate::{
    children::Closed,
    model::agents::Agent,
    model::agents::AgentKey,
    model::events::{ChildKind, Focus},
    model::spans::{Spans, StatusSpan},
    model::status::Status,
    pricing::{Catalog, Settings},
    settled::{ClosedAttention, RunRow},
    stored::Stored,
};
use serde_json::{Value, json};

#[derive(Clone, Debug)]
pub struct Window {
    pub day: String,
    pub start: i64,
    pub end: i64,
}

const STORED_SUSPECT_REASON: &str = "End time estimated from incomplete history";

const MAX_WINDOW_MS: i64 = 4 * 24 * 60 * 60 * 1000;
pub const MAX_WAITS_WINDOW_MS: i64 = 31 * 24 * 60 * 60 * 1000;

impl Window {
    pub fn utc(start: i64, end: i64) -> Option<Self> {
        Self::utc_within(start, end, MAX_WINDOW_MS)
    }

    pub fn utc_within(start: i64, end: i64, longest: i64) -> Option<Self> {
        if start < 0 || start >= end || end - start > longest {
            return None;
        }
        Some(Self {
            day: format!("{start}/{end}"),
            start,
            end,
        })
    }

    pub fn from_query(query: &str) -> Result<Self, &'static str> {
        Self::from_query_within(
            query,
            MAX_WINDOW_MS,
            "window must be positive and at most 4 days",
        )
    }

    pub fn from_query_within(
        query: &str,
        longest: i64,
        too_long: &'static str,
    ) -> Result<Self, &'static str> {
        let param = |name: &str| {
            query
                .split('&')
                .filter_map(|pair| pair.split_once('='))
                .find(|(key, _)| *key == name)
                .map(|(_, value)| value)
        };
        let (Some(start), Some(end)) = (param("start"), param("end")) else {
            let Some(day) = param("day") else {
                return Err("need start and end, or day");
            };
            return Self::local(day).ok_or("day must be YYYY-MM-DD");
        };
        let (Ok(start), Ok(end)) = (start.parse(), end.parse()) else {
            return Err("start and end must be UTC milliseconds");
        };
        Self::utc_within(start, end, longest).ok_or(too_long)
    }

    pub fn local(day: &str) -> Option<Self> {
        use chrono::{Local, NaiveDate, TimeZone};
        if day.len() != 10 {
            return None;
        }
        let date = NaiveDate::parse_from_str(day, "%Y-%m-%d").ok()?;
        let start = Local
            .from_local_datetime(&date.and_hms_opt(0, 0, 0)?)
            .earliest()?
            .timestamp_millis();
        let end = Local
            .from_local_datetime(&date.succ_opt()?.and_hms_opt(0, 0, 0)?)
            .earliest()?
            .timestamp_millis();
        Some(Self {
            day: day.into(),
            start,
            end,
        })
    }
}

pub struct History {
    pub version: u64,
    pub generated_at: i64,
    pub agents: Vec<Agent>,
    pub usage: Vec<crate::model::events::Usage>,
    pub activity: Vec<(i64, bool)>,
    pub focus: Vec<(i64, Focus)>,
}

const ACTIVE_HOLD_CAP: i64 = 2 * 60 * 60 * 1000;

pub fn activity_spans(edges: &[(i64, bool)], window: &Window, now: i64) -> Vec<Value> {
    let mut out = Vec::new();
    for (i, (at, active)) in edges.iter().enumerate() {
        let next = edges.get(i + 1).map(|edge| edge.0);
        let hold = (*active).then(|| at.saturating_add(ACTIVE_HOLD_CAP));
        let end = match (next, hold) {
            (Some(next), Some(hold)) => Some(next.min(hold)),
            (Some(next), None) => Some(next),
            (None, Some(hold)) if hold <= now => Some(hold),
            (None, _) => None,
        };
        let start = (*at).max(window.start);
        if start >= window.end || end.is_some_and(|end| end <= window.start) {
            continue;
        }
        let end = match end {
            None if window.end >= now => None,
            end => Some(end.unwrap_or(i64::MAX).min(window.end)),
        };
        out.push(json!([
            start - window.start,
            end.map(|end| end - start),
            u8::from(*active)
        ]));
    }
    out
}

#[cfg(feature = "attention")]
pub const INPUT_IDLE_AFTER_MS: i64 = 60_000;

#[cfg(feature = "attention")]
pub fn input_activity(edges: &[(i64, bool)], now: i64) -> Vec<(i64, bool)> {
    let mut out = Vec::new();
    let mut state = None;
    for (i, (at, active)) in edges.iter().copied().enumerate() {
        if active {
            if state != Some(true) {
                out.push((at, true));
            }
            state = Some(true);
            continue;
        }
        if state.is_none() {
            out.push((at, true));
            state = Some(true);
        }
        if state == Some(false) {
            continue;
        }
        let next = edges.get(i + 1).map_or(now, |edge| edge.0);
        let idle_at = at.saturating_add(INPUT_IDLE_AFTER_MS);
        if next >= idle_at {
            out.push((idle_at, false));
            state = Some(false);
        }
    }
    out
}

pub fn focus_spans<'a>(
    edges: &'a [(i64, Focus)],
    window: &Window,
    now: i64,
    lane: Option<(i64, Option<i64>)>,
) -> Vec<(i64, Option<i64>, &'a Focus)> {
    focus_spans_at(edges, 0..edges.len(), window, now, lane)
}

fn focus_spans_at<'a>(
    edges: &'a [(i64, Focus)],
    indices: impl IntoIterator<Item = usize>,
    window: &Window,
    now: i64,
    lane: Option<(i64, Option<i64>)>,
) -> Vec<(i64, Option<i64>, &'a Focus)> {
    let (low, high) = lane.map_or((window.start, None), |(start, end)| {
        (start.max(window.start), end)
    });
    let mut out = Vec::new();
    for i in indices {
        let (at, target) = &edges[i];
        if *target == Focus::None {
            continue;
        }
        let next = edges.get(i + 1).map(|edge| edge.0);
        let start = (*at).max(low);
        let end = match (next, high) {
            (Some(next), Some(high)) => Some(next.min(high)),
            (Some(next), None) => Some(next),
            (None, high) => high,
        };
        if start >= window.end || end.is_some_and(|end| end <= start) {
            continue;
        }
        let end = match end {
            None if window.end >= now => None,
            end => Some(end.unwrap_or(i64::MAX).min(window.end)),
        };
        out.push((start - window.start, end.map(|end| end - start), target));
    }
    out
}

pub fn envelope(history: History, window: &Window) -> Value {
    envelope_with(history, window, &[])
}

pub fn envelope_with(history: History, window: &Window, finished: &[Closed]) -> Value {
    let value = build(
        history,
        window,
        finished,
        &[],
        &[],
        &[],
        &[],
        &[],
        None,
        &[],
        &[],
    );
    with_operator(value, &Stored::default(), window)
}

pub fn envelope_stored(history: History, window: &Window, stored: &Stored) -> Value {
    envelope_priced(history, window, stored, None, &Settings::default(), &[])
}

pub fn envelope_priced(
    history: History,
    window: &Window,
    stored: &Stored,
    prices: Option<&Catalog>,
    settings: &Settings,
    plan: &[crate::plan::Sample],
) -> Value {
    let History {
        version,
        generated_at,
        agents,
        usage,
        activity,
        focus,
    } = history;
    let first = activity.first().map(|edge| edge.0);
    let mut edges: Vec<_> = stored
        .activity
        .iter()
        .copied()
        .filter(|edge| first.is_none_or(|first| edge.0 < first))
        .collect();
    edges.extend(activity);
    #[cfg(feature = "attention")]
    if stored.input.first().is_some_and(|edge| edge.0 < window.end) {
        let now = generated_at.max(chrono::Utc::now().timestamp_millis());
        let input = input_activity(&stored.input, now);
        if let Some(first) = input.first().map(|edge| edge.0) {
            edges.retain(|edge| edge.0 < first);
            edges.extend(input);
        }
    }
    let first = focus.first().map(|edge| edge.0);
    let mut focus_edges: Vec<_> = stored
        .focus
        .iter()
        .filter(|edge| first.is_none_or(|first| edge.0 < first))
        .cloned()
        .collect();
    focus_edges.extend(focus);
    let history = History {
        version,
        generated_at,
        agents: merge_stored(agents, stored),
        usage,
        activity: edges,
        focus: focus_edges,
    };
    let value = build(
        history,
        window,
        &stored.children,
        &stored.attention,
        &stored.tool_waits,
        &stored.tool_calls,
        &stored.workflows,
        &stored.workers,
        prices.filter(|_| !settings.off),
        &settings.billing,
        plan,
    );
    let value = match settings.off {
        true => without_cost(value),
        false => value,
    };
    with_operator(value, stored, window)
}

#[cfg(feature = "attention")]
fn with_operator(mut value: Value, stored: &Stored, window: &Window) -> Value {
    value["operator"] = operator_json(&stored.operator, window);
    value["operator"]["since"] = json!(stored.operator_since.map(|since| since - window.start));
    value["readers"] = readers_json(
        &stored.readers,
        window,
        chrono::Utc::now().timestamp_millis(),
    );
    value
}

#[cfg(feature = "attention")]
struct Reading {
    start: i64,
    window: u32,
    resource: String,
    title: String,
    session: String,
}

// A pid holds one attachment; its next edge ends it.
#[cfg(feature = "attention")]
pub fn readers_json(edges: &[(i64, crate::history::Edge)], window: &Window, now: i64) -> Value {
    use crate::history::Edge;
    let mut held: std::collections::BTreeMap<i32, Reading> = std::collections::BTreeMap::new();
    let mut spans: Vec<(i32, Reading, Option<i64>)> = Vec::new();
    let mut ordered: Vec<&(i64, Edge)> = edges.iter().collect();
    ordered.sort_by_key(|(at, _)| *at);
    for (at, edge) in ordered {
        let pid = match edge {
            Edge::ReaderAttach { pid, .. } | Edge::ReaderDetach { pid } => *pid,
            _ => continue,
        };
        if let Some(reading) = held.remove(&pid) {
            spans.push((pid, reading, Some(*at)));
        }
        if let Edge::ReaderAttach {
            window,
            resource,
            title,
            session: Some(session),
            ..
        } = edge
        {
            held.insert(
                pid,
                Reading {
                    start: *at,
                    window: *window,
                    resource: resource.clone(),
                    title: title.clone(),
                    session: session.clone(),
                },
            );
        }
    }
    spans.extend(held.into_iter().map(|(pid, reading)| (pid, reading, None)));
    spans.sort_by_key(|(pid, reading, _)| (reading.start, *pid));
    let mut out = Vec::new();
    for (pid, reading, end) in spans {
        let start = reading.start.max(window.start);
        let end = match end {
            None if window.end > now => None,
            end => Some(end.unwrap_or(window.end).min(window.end)),
        };
        if start >= window.end || end.is_some_and(|end| end <= start) {
            continue;
        }
        out.push(json!({
            "start": start - window.start,
            "end": end.map(|end| end - window.start),
            "pid": pid,
            "window": reading.window,
            "resource": reading.resource,
            "title": reading.title,
            "session_id": reading.session,
        }));
    }
    out.into()
}

#[cfg(not(feature = "attention"))]
fn with_operator(value: Value, _: &Stored, _: &Window) -> Value {
    value
}

fn pid_id(agent: &Agent) -> String {
    let (pid, starttime, boot) = agent.key().parts();
    format!("pid:{pid}:{starttime}:{boot:032x}")
}

fn merge_runs(spans: &mut Spans, runs: &[&RunRow]) {
    let keep: Vec<StatusSpan> = runs
        .iter()
        .filter(|run| {
            !spans
                .settled
                .iter()
                .chain(&spans.hot)
                .any(|have| have.start < run.end && run.start < have.end.unwrap_or(i64::MAX))
        })
        .map(|run| StatusSpan {
            start: run.start,
            end: Some(run.end),
            status: Status::from_u8(run.status),
        })
        .collect();
    if keep.is_empty() {
        return;
    }
    let mut all = std::mem::take(&mut spans.settled);
    all.append(&mut spans.hot);
    all.extend(keep);
    all.sort_by_key(|run| run.start);
    spans.settled = all;
}

fn lane_identity(field: &serde_json::Value) -> Option<(i64, i64)> {
    Some((field["pid"].as_i64()?, field["starttime"].as_i64()?))
}

pub fn nest_lanes(lanes: Vec<serde_json::Value>) -> Vec<serde_json::Value> {
    let own: Vec<Option<(i64, i64)>> = lanes.iter().map(lane_identity).collect();
    let parent: Vec<Option<(i64, i64)>> =
        lanes.iter().map(|l| lane_identity(&l["parent"])).collect();
    let present: std::collections::HashSet<(i64, i64)> = own.iter().flatten().copied().collect();
    let mut last: std::collections::HashMap<(i64, i64), usize> = std::collections::HashMap::new();
    let mut under: std::collections::HashMap<(i64, i64), Vec<usize>> =
        std::collections::HashMap::new();
    for i in 0..lanes.len() {
        if let Some(key) = own[i] {
            last.insert(key, i);
        }
        if let Some(key) = parent[i].filter(|key| present.contains(key) && Some(*key) != own[i]) {
            under.entry(key).or_default().push(i);
        }
    }
    let nested =
        |i: usize| parent[i].is_some_and(|key| present.contains(&key) && Some(key) != own[i]);
    let mut order = Vec::with_capacity(lanes.len());
    let mut placed = vec![false; lanes.len()];
    let mut stack: Vec<usize> = (0..lanes.len()).rev().filter(|i| !nested(*i)).collect();
    while let Some(i) = stack.pop() {
        if std::mem::replace(&mut placed[i], true) {
            continue;
        }
        order.push(i);
        let Some(key) = own[i].filter(|key| last.get(key) == Some(&i)) else {
            continue;
        };
        stack.extend(
            under
                .get(&key)
                .into_iter()
                .flatten()
                .rev()
                .filter(|c| !placed[**c]),
        );
    }
    order.extend((0..lanes.len()).filter(|i| !placed[*i]));
    let mut lanes: Vec<Option<serde_json::Value>> = lanes.into_iter().map(Some).collect();
    order.into_iter().filter_map(|i| lanes[i].take()).collect()
}

type Episodes<'a> = Vec<(String, Vec<&'a RunRow>)>;

fn ghost(row: &crate::settled::AgentRow, episodes: &Episodes) -> Option<Agent> {
    let harness = crate::Harness::from_name(&row.harness).unwrap_or(crate::Harness::Claude);
    let mut agent = match (row.key, harness) {
        (crate::model::agents::AgentKey::Process(key), harness) => {
            let process = crate::Process {
                pid: key.pid,
                ppid: 0,
                tty: 0,
                harness,
                cwd: row.cwd.as_deref().map(std::path::PathBuf::from),
                state: crate::sys::ProcState::Sleeping,
                starttime: key.starttime,
                boot: key.boot,
                parent: None,
            };
            Agent::new(process, row.observed_at)
        }
        (crate::model::agents::AgentKey::Reported { serial }, crate::Harness::External(source)) => {
            let cwd = row.cwd.as_deref().map(std::path::PathBuf::from);
            Agent::reported(source, serial, cwd, row.observed_at)
        }
        (crate::model::agents::AgentKey::Reported { .. }, _) => return None,
    };
    agent.title = row.title.clone();
    agent.project = row.project.clone();
    agent.ended_at = row.ended_at;
    agent.session = row.session.clone();
    let mut ordered: Vec<_> = episodes.iter().collect();
    ordered.sort_by_key(|(session, runs)| (session.is_empty(), runs[0].start));
    for (session, runs) in ordered {
        let mut spans = Spans::default();
        merge_runs(&mut spans, runs);
        let current = if session.is_empty() {
            row.session.is_none()
        } else {
            row.session.as_ref() == Some(session)
        };
        if current {
            agent.spans = spans;
        } else if !session.is_empty() {
            agent.previous.push((session.clone(), spans));
        }
    }
    Some(agent)
}

fn merge_stored(mut agents: Vec<Agent>, stored: &Stored) -> Vec<Agent> {
    let mut by_agent: Vec<(AgentKey, Episodes)> = Vec::new();
    for run in &stored.runs {
        let at = match by_agent.iter().position(|(key, _)| *key == run.key) {
            Some(at) => at,
            None => {
                by_agent.push((run.key, Vec::new()));
                by_agent.len() - 1
            }
        };
        let episodes = &mut by_agent[at].1;
        match episodes
            .iter_mut()
            .find(|(session, _)| *session == run.session)
        {
            Some((_, runs)) => runs.push(run),
            None => episodes.push((run.session.clone(), vec![run])),
        }
    }
    let mut added = false;
    for (key, episodes) in &by_agent {
        let Some(agent) = agents.iter_mut().find(|a| a.key() == *key) else {
            let Some(row) = stored.agents.iter().find(|row| row.key == *key) else {
                continue;
            };
            let Some(ghost) = ghost(row, episodes) else {
                continue;
            };
            agents.push(ghost);
            added = true;
            continue;
        };
        let current = agent.session.clone().unwrap_or_else(|| pid_id(agent));
        let mut inserted = false;
        for (session, runs) in episodes {
            let id = if session.is_empty() {
                pid_id(agent)
            } else {
                session.clone()
            };
            if id == current {
                merge_runs(&mut agent.spans, runs);
            } else if let Some((_, spans)) = agent.previous.iter_mut().find(|(have, _)| *have == id)
            {
                merge_runs(spans, runs);
            } else if !session.is_empty() {
                let mut spans = Spans::default();
                merge_runs(&mut spans, runs);
                agent.previous.push((id, spans));
                inserted = true;
            }
        }
        if inserted {
            agent
                .previous
                .sort_by_key(|(_, spans)| spans.settled.first().map_or(i64::MAX, |run| run.start));
        }
    }
    if added {
        agents.sort_by_key(|a| (a.observed_at, a.key().parts().0, a.key().parts().1));
    }
    agents
}

type LaneRuns = (AgentKey, Vec<(i64, Option<i64>)>);

fn wait_spans(
    spans: &Spans,
    stored: &[crate::settled::ClosedWait],
    session: &str,
    writer: &str,
    window: &Window,
    permission: &[(i64, Option<i64>)],
) -> Vec<Value> {
    let live = spans
        .tool_waits
        .iter()
        .filter(|s| s.writer == writer)
        .map(|s| (s.start, s.end));
    let saved = stored
        .iter()
        .filter(|w| w.session == session && w.writer == writer)
        .map(|w| (w.start, Some(w.end)));
    let mut all: Vec<_> = live
        .chain(saved)
        .filter(|(start, end)| *start < window.end && end.is_none_or(|end| end > window.start))
        .collect();
    all.sort_by_key(|(start, _)| *start);
    let mut merged: Vec<(i64, Option<i64>)> = Vec::new();
    for (start, end) in all {
        let Some(last) = merged.last_mut() else {
            merged.push((start, end));
            continue;
        };
        let Some(last_end) = last.1 else {
            continue;
        };
        if start > last_end {
            merged.push((start, end));
            continue;
        }
        last.1 = end.map(|end| end.max(last_end));
    }
    subtract_spans(merged, permission)
        .into_iter()
        .map(|(start, end)| {
            let from = start.max(window.start);
            json!([
                from - window.start,
                end.map(|end| end.min(window.end) - from)
            ])
        })
        .collect()
}

fn service_chips(spans: &Spans) -> Vec<Value> {
    spans
        .tasks
        .tasks()
        .iter()
        .filter(|task| task.end.is_none())
        .filter_map(|task| task.service.as_ref())
        .map(|service| json!({"source": service.source, "name": service.name, "port": service.port, "state": service.state.name()}))
        .collect()
}

fn task_spans(spans: &Spans, window: &Window) -> Vec<Value> {
    use crate::model::tasks::{Role, TaskKind};
    spans
        .tasks
        .tasks()
        .iter()
        .filter(|task| {
            task.start < window.end && task.end.is_none_or(|(end, _)| end > window.start)
        })
        .map(|task| {
            let from = task.start.max(window.start);
            let kind = match task.kind {
                TaskKind::Agent => "agent",
                TaskKind::Process => "process",
                TaskKind::Timer => "timer",
                TaskKind::External => "external",
            };
            let role = match spans.tasks.role(task, &spans.classifier).0 {
                Role::Service => "service",
                Role::Work => "work",
            };
            let counts = task.kind != TaskKind::Agent || task.evident;
            json!([
                from - window.start,
                task.end.map(|(end, _)| end.min(window.end) - from),
                kind,
                task.command,
                role,
                counts
            ])
        })
        .collect()
}

fn subtract_spans(
    spans: Vec<(i64, Option<i64>)>,
    holes: &[(i64, Option<i64>)],
) -> Vec<(i64, Option<i64>)> {
    let mut holes = holes.to_vec();
    holes.sort_by_key(|(start, _)| *start);
    let mut out = Vec::new();
    for (start, end) in spans {
        let mut cursor = start;
        for (hole_start, hole_end) in &holes {
            if end.is_some_and(|end| *hole_start >= end) {
                break;
            }
            if hole_end.is_some_and(|hole_end| hole_end <= cursor) {
                continue;
            }
            if *hole_start > cursor {
                out.push((cursor, Some(*hole_start)));
            }
            let Some(hole_end) = hole_end else {
                cursor = i64::MAX;
                break;
            };
            cursor = cursor.max(*hole_end);
        }
        if cursor == i64::MAX {
            continue;
        }
        if end.is_some_and(|end| cursor >= end) {
            continue;
        }
        out.push((cursor, end));
    }
    out
}

fn call_spans(
    calls: &[crate::model::events::ToolCall],
    session: &str,
    writer: &str,
    window: &Window,
) -> Vec<Value> {
    calls
        .iter()
        .filter(|call| call.session == session && call.writer == writer)
        .filter(|call| call.start < window.end && call.end > window.start)
        .map(|call| {
            let from = call.start.max(window.start);
            json!([
                from - window.start,
                call.end.min(window.end) - from,
                call.category,
                call.command,
                call.description
            ])
        })
        .collect()
}

fn episodes_of<'a>(agent: &'a Agent, current: &'a str) -> Vec<(&'a str, &'a Spans)> {
    agent
        .previous
        .iter()
        .map(|(id, spans)| (id.as_str(), spans))
        .chain(std::iter::once((current, &agent.spans)))
        .collect()
}

fn windowed_runs<'a>(spans: &'a Spans, window: &Window) -> Vec<&'a StatusSpan> {
    spans
        .settled
        .iter()
        .chain(&spans.hot)
        .filter(|run| run.start < window.end && run.end.is_none_or(|end| end > window.start))
        .collect()
}

fn owner(lanes: &[LaneRuns], at: i64) -> AgentKey {
    let order = |key: &AgentKey| key.parts();
    let covering = lanes
        .iter()
        .filter_map(|(key, runs)| {
            let started = runs
                .iter()
                .filter(|(start, end)| *start <= at && end.is_none_or(|end| at < end))
                .map(|(start, _)| *start)
                .max()?;
            Some((std::cmp::Reverse(started), order(key), *key))
        })
        .min_by_key(|(started, order, _)| (*started, *order));
    if let Some((_, _, key)) = covering {
        return key;
    }
    let distance = |(start, end): &(i64, Option<i64>)| match end {
        _ if at < *start => start - at,
        Some(end) => at - end,
        None => 0,
    };
    lanes
        .iter()
        .filter_map(|(key, runs)| Some((runs.iter().map(distance).min()?, order(key), *key)))
        .min_by_key(|(near, order, _)| (*near, *order))
        .map(|(_, _, key)| key)
        .unwrap()
}

pub use crate::pricing::{Route, route};

fn without_cost(mut value: Value) -> Value {
    if let Some(totals) = value["totals"].as_object_mut() {
        for key in [
            "cost_usd",
            "spend_usd",
            "plan_usd",
            "unpriced_models",
            "prices_fetched_at",
        ] {
            totals.remove(key);
        }
        if let Some(plan) = totals.get_mut("plan").and_then(Value::as_object_mut) {
            plan.remove("unattributed");
        }
    }
    let sessions = value["detail"]["sessions"].as_object_mut();
    for session in sessions.into_iter().flat_map(|s| s.values_mut()) {
        let Some(session) = session.as_object_mut() else {
            continue;
        };
        session.remove("plan_share");
        let usage = session.get_mut("usage").and_then(Value::as_array_mut);
        for report in usage.into_iter().flatten().filter_map(Value::as_object_mut) {
            for key in ["cost_usd", "estimated_usd", "route"] {
                report.remove(key);
            }
        }
    }
    value
}

#[allow(clippy::too_many_arguments)]
fn build(
    history: History,
    window: &Window,
    finished: &[Closed],
    finished_attention: &[ClosedAttention],
    finished_waits: &[crate::settled::ClosedWait],
    finished_calls: &[crate::model::events::ToolCall],
    saved_workflows: &[crate::model::workflows::Run],
    saved_workers: &[crate::model::workflows::Worker],
    prices: Option<&Catalog>,
    billing: &[crate::pricing::Billing],
    plan: &[crate::plan::Sample],
) -> Value {
    let mut workflows: std::collections::BTreeMap<(String, String), crate::model::workflows::Run> =
        saved_workflows
            .iter()
            .map(|run| ((run.session.clone(), run.id.clone()), run.clone()))
            .collect();
    for record in finished.iter().filter(|c| c.kind == ChildKind::Workflow) {
        workflows
            .entry((record.session.clone(), record.id.clone()))
            .or_insert_with(|| crate::model::workflows::Run {
                updated_at: 0,
                session: record.session.clone(),
                id: record.id.clone(),
                label: record.label.clone(),
                start: record.start,
                last_activity: record.end,
                end: Some(record.end),
                status: "unknown".into(),
            });
    }
    let mut workers: std::collections::HashMap<(String, String), crate::model::workflows::Worker> =
        saved_workers
            .iter()
            .map(|worker| ((worker.session.clone(), worker.id.clone()), worker.clone()))
            .collect();
    for agent in &history.agents {
        let session = agent.session.clone().unwrap_or_else(|| pid_id(agent));
        for (_, spans) in episodes_of(agent, &session) {
            for run in spans.workflows.values() {
                let key = (run.session.clone(), run.id.clone());
                if let Some(old) = workflows.get_mut(&key) {
                    old.merge(run.clone());
                } else {
                    workflows.insert(key, run.clone());
                }
            }
            for worker in spans.workers.values() {
                workers.insert((worker.session.clone(), worker.id.clone()), worker.clone());
            }
        }
    }
    let mut lanes = Vec::new();
    let mut local_edges: std::collections::HashMap<AgentKey, Vec<usize>> =
        std::collections::HashMap::new();
    for (i, (_, target)) in history.focus.iter().enumerate() {
        if let Focus::Local(key) = target {
            local_edges.entry(*key).or_default().push(i);
        }
    }
    let mut sessions = serde_json::Map::new();
    let mut by_status = [0i64; Status::ALL.len()];
    let mut attention = Vec::new();
    let mut fanout = 0;
    let mut agent_detail = serde_json::Map::new();
    let mut totals = [0u64; 4];
    let mut cost = Some(0u64);
    if history.usage.is_empty() {
        cost = None;
    }
    let mut routes = [(0u64, 0usize, 0usize); 2];
    let mut unpriced: [std::collections::BTreeSet<String>; 2] = Default::default();
    let agent_of_key: std::collections::HashMap<AgentKey, &Agent> = history
        .agents
        .iter()
        .map(|agent| (agent.key(), agent))
        .collect();
    let agent_of_session: std::collections::HashMap<&str, &Agent> = history
        .agents
        .iter()
        .filter_map(|agent| Some((agent.session.as_deref()?, agent)))
        .collect();
    let mut usage = std::collections::BTreeMap::<
        String,
        std::collections::BTreeMap<String, ([u64; 4], Option<u64>, Option<u64>, Route)>,
    >::new();
    let mut spends = Vec::new();
    for report in &history.usage {
        let agent = agent_of_key
            .get(&report.key)
            .or_else(|| agent_of_session.get(report.session.as_str()));
        let harness = agent.map(|agent| agent.harness);
        let session = crate::pricing::Session {
            harness,
            cwd: agent.and_then(|agent| agent.cwd.as_deref()),
            provider: agent.and_then(|agent| agent.provider.as_deref()),
        };
        let route = route(billing, &session, report);
        let estimate = crate::pricing::estimate(prices, report, None).micros;
        for (sum, n) in totals.iter_mut().zip(report.tokens) {
            *sum = sum.saturating_add(n);
        }
        cost = cost
            .zip(report.cost_micros)
            .map(|(a, b)| a.saturating_add(b));
        let provider = match harness {
            Some(crate::Harness::Claude) => Some("claude"),
            Some(crate::Harness::Codex) => Some("codex"),
            Some(crate::Harness::Pi | crate::Harness::Opencode | crate::Harness::External(_))
            | None => None,
        };
        if let Some(provider) = provider.filter(|_| route == Route::Plan) {
            spends.push(crate::plan::Spend {
                at: report.at,
                provider,
                model: &report.model,
                session: &report.session,
                weight: estimate.unwrap_or(0),
            });
        }
        match estimate {
            Some(n) => {
                let sum = &mut routes[route as usize];
                sum.0 = sum.0.saturating_add(n);
                sum.1 += 1;
            }
            None => {
                routes[route as usize].2 += 1;
                unpriced[route as usize].insert(report.model.clone());
            }
        }
        let group = usage
            .entry(report.session.clone())
            .or_default()
            .entry(report.model.clone())
            .or_insert(([0; 4], Some(0), Some(0), route));
        for (sum, n) in group.0.iter_mut().zip(report.tokens) {
            *sum = sum.saturating_add(n);
        }
        group.1 = group
            .1
            .zip(report.cost_micros)
            .map(|(a, b)| a.saturating_add(b));
        group.2 = group.2.zip(estimate).map(|(a, b)| a.saturating_add(b));
    }
    let usd = |micros: Option<u64>| micros.map(|n| n as f64 / 1_000_000.);
    let shares = crate::plan::attribute(plan, &spends, window.start);
    let limits: Vec<Value> = crate::plan::latest(plan, window.end)
        .into_iter()
        .map(|s| json!({"id": s.id(), "provider": s.provider, "label": s.label, "percent": s.percent, "resets_at": s.resets_at, "at": s.at}))
        .collect();
    let routed = |(micros, priced, unpriced): (u64, usize, usize)| {
        (priced > 0 || unpriced == 0).then(|| micros as f64 / 1_000_000.)
    };
    let mut session_lanes: std::collections::HashMap<String, Vec<LaneRuns>> =
        std::collections::HashMap::new();
    for agent in &history.agents {
        let lane_id = agent.session.clone().unwrap_or_else(|| pid_id(agent));
        for (id, spans) in episodes_of(agent, &lane_id) {
            let runs = windowed_runs(spans, window);
            if runs.is_empty() {
                continue;
            }
            let intervals = runs.iter().map(|run| (run.start, run.end)).collect();
            session_lanes
                .entry(id.into())
                .or_default()
                .push((agent.key(), intervals));
        }
    }
    for agent in &history.agents {
        let id = agent.session.clone().unwrap_or_else(|| pid_id(agent));
        for (id, spans) in episodes_of(agent, &id) {
            let runs = windowed_runs(spans, window);
            if runs.is_empty() {
                continue;
            }
            let lanes_here = session_lanes.get(id).map_or(&[][..], Vec::as_slice);
            let owns = |at: i64| lanes_here.len() < 2 || owner(lanes_here, at) == agent.key();
            let start = runs[0].start.max(window.start);
            let end = runs.last().unwrap().end.map(|end| end.min(window.end));
            let before = (runs[0].status == Status::Suspended)
                .then(|| {
                    spans
                        .settled
                        .iter()
                        .chain(&spans.hot)
                        .rfind(|run| run.end == Some(runs[0].start))
                })
                .flatten()
                .map(|run| run.status)
                .filter(|status| *status != Status::Unknown && *status != Status::Suspended);
            let mut segments = Vec::new();
            for run in runs {
                let a = run.start.max(window.start);
                let b = run.end.map(|end| end.min(window.end));
                let dur = b.map(|end| (end - a).max(0));
                if let Some(dur) = dur {
                    by_status[run.status as usize] += dur;
                    if run.status == Status::Permission {
                        attention.push((a, b.unwrap()));
                        fanout += dur;
                    }
                }
                segments.push(json!([dur, run.status as u8]));
            }
            let reports: Vec<_> = usage.get(id).into_iter().flat_map(|models| models.iter()).map(|(model,(tokens,cost,estimate,route))|
                json!({"model": model, "tokens": {"input": tokens[0], "output": tokens[1], "cache_read": tokens[2], "cache_create": tokens[3]}, "cost_usd": usd(*cost), "estimated_usd": usd(*estimate), "route": route.name()})).collect();
            sessions.insert(id.into(), json!({"name": agent.title, "usage": reports, "plan_share": shares.sessions.get(id)}));
            let mut children = Vec::new();
            let mut ids: Vec<_> = spans.children.keys().collect();
            ids.sort();
            for id in ids {
                let child = &spans.children[id];
                let activity: Vec<_> = spans
                    .activity
                    .iter()
                    .filter(|s| {
                        s.writer == *id
                            && s.start < window.end
                            && s.end.is_none_or(|end| end > window.start)
                    })
                    .map(|s| {
                        json!([
                            s.start.max(window.start) - window.start,
                            s.end
                                .map(|end| end.min(window.end) - s.start.max(window.start))
                        ])
                    })
                    .collect();
                let attention: Vec<_> = spans
                    .attention
                    .iter()
                    .filter(|s| {
                        s.writer == *id
                            && s.start < window.end
                            && s.end.is_none_or(|end| end > window.start)
                    })
                    .map(|s| {
                        json!([
                            s.start.max(window.start) - window.start,
                            s.end
                                .map(|end| end.min(window.end) - s.start.max(window.start)),
                            u8::from(s.user_input)
                        ])
                    })
                    .collect();
                if activity.is_empty() && attention.is_empty() {
                    continue;
                }
                children.push(json!({"id": id, "type": child.label, "activity": activity, "attention": attention, "suspect": child.placeholder}));
                agent_detail.insert(id.clone(), json!({"name": child.label}));
            }
            for record in finished
                .iter()
                .filter(|record| record.session == id && owns(record.start))
                .filter(|record| record.kind != ChildKind::Workflow)
            {
                let in_memory = spans.children.contains_key(&record.id)
                    && spans.activity.iter().any(|s| {
                        s.writer == record.id
                            && s.start < record.end
                            && s.end.is_none_or(|end| end > record.start)
                    });
                if in_memory {
                    continue;
                }
                let bar = json!([
                    record.start.max(window.start) - window.start,
                    record.end.min(window.end) - record.start.max(window.start)
                ]);
                let existing = children
                    .iter_mut()
                    .find(|child| child["id"] == record.id.as_str());
                let Some(existing) = existing else {
                    let mut child = json!({"id": record.id, "type": record.label, "activity": [bar], "attention": [], "suspect": record.suspect});
                    if record.suspect {
                        child["suspect_reason"] = json!(STORED_SUSPECT_REASON);
                    }
                    children.push(child);
                    agent_detail.insert(record.id.clone(), json!({"name": record.label}));
                    continue;
                };
                let activity = existing["activity"].as_array_mut().unwrap();
                if activity.iter().any(|span| span[1].is_null()) {
                    continue;
                }
                activity.push(bar);
                if existing["suspect"] == true && !record.suspect {
                    existing["suspect"] = json!(false);
                    existing.as_object_mut().unwrap().remove("suspect_reason");
                }
            }
            for record in finished_attention
                .iter()
                .filter(|record| record.session == id && owns(record.start))
            {
                let in_memory = spans.children.contains_key(&record.id)
                    && spans.attention.iter().any(|s| {
                        s.writer == record.id
                            && s.start < record.end
                            && s.end.is_none_or(|end| end > record.start)
                    });
                if in_memory {
                    continue;
                }
                let bar = json!([
                    record.start.max(window.start) - window.start,
                    record.end.min(window.end) - record.start.max(window.start),
                    u8::from(record.user_input)
                ]);
                let existing = children
                    .iter_mut()
                    .find(|child| child["id"] == record.id.as_str());
                let Some(existing) = existing else {
                    let label = finished
                        .iter()
                        .find(|c| c.session == id && c.id == record.id)
                        .map(|c| c.label.clone())
                        .unwrap_or_default();
                    children.push(json!({"id": record.id, "type": label, "activity": [], "attention": [bar], "suspect": record.placeholder}));
                    agent_detail.insert(record.id.clone(), json!({"name": label}));
                    continue;
                };
                existing["attention"].as_array_mut().unwrap().push(bar);
            }
            children.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
            for child in &mut children {
                let child_id = child["id"].as_str().unwrap_or_default().to_owned();
                let held: Vec<(i64, Option<i64>)> = child["attention"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|span| {
                        let offset = span[0].as_i64()?;
                        Some((
                            window.start + offset,
                            span[1]
                                .as_i64()
                                .map(|length| window.start + offset + length),
                        ))
                    })
                    .collect();
                child["tool_waits"] = json!(wait_spans(
                    spans,
                    finished_waits,
                    id,
                    &child_id,
                    window,
                    &held
                ));
                child["tool_calls"] = json!(call_spans(finished_calls, id, &child_id, window));
                if let Some(worker) = child["id"]
                    .as_str()
                    .and_then(|child_id| workers.get(&(id.into(), child_id.into())))
                {
                    child["workflow_id"] = json!(worker.workflow);
                    child["description"] = json!(worker.description);
                    child["phase"] = json!(worker.phase);
                }
            }
            let lane_workflows: Vec<_> = workflows
                .values()
                .filter(|run| {
                    run.session == id
                        && run.start < window.end
                        && run.end.is_none_or(|end| end > window.start)
                        && run.start < end.unwrap_or(window.end)
                        && run.end.is_none_or(|stop| stop > start)
                })
                .map(|run| {
                    json!({"id": run.id, "name": run.label, "status": run.status,
                    "start": run.start.max(window.start) - window.start,
                    "end": run.end.map(|end| end.min(window.end) - window.start)})
                })
                .collect();
            let own = local_edges.get(&agent.key()).map_or(&[][..], Vec::as_slice);
            let focus: Vec<_> = focus_spans_at(
                &history.focus,
                own.iter().copied(),
                window,
                history.generated_at,
                Some((start, end)),
            )
            .into_iter()
            .map(|(offset, length, _)| json!([offset, length]))
            .collect();
            let held: Vec<(i64, Option<i64>)> = spans
                .settled
                .iter()
                .chain(&spans.hot)
                .filter(|run| run.status == Status::Permission)
                .map(|run| (run.start, run.end))
                .collect();
            let mut lane = json!({"id": id, "pid": agent.key().parts().0, "starttime": agent.key().parts().1,
                "agent": agent.harness.name(), "source": "local", "project": agent.project,
                "start": start - window.start, "end": end.map(|end| end - window.start),
                "segments": segments, "children": children, "workflows": lane_workflows, "focus": focus, "suspect": false,
                "tool_waits": wait_spans(spans, finished_waits, id, "", window, &held),
                "tool_calls": call_spans(finished_calls, id, "", window), "tasks": task_spans(spans, window), "services": service_chips(spans) });
            if let Some(status) = before {
                lane["before"] = json!(status as u8);
            }
            if let Some(parent) = agent.process().and_then(|p| p.parent) {
                lane["parent"] = json!({"pid": parent.pid, "starttime": parent.starttime});
            }
            lanes.push(lane);
        }
    }
    let lanes = nest_lanes(lanes);
    attention.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (a, b) in attention {
        if let Some(last) = merged.last_mut().filter(|last| last.1 >= a) {
            last.1 = last.1.max(b);
        } else {
            merged.push((a, b));
        }
    }
    let union: i64 = merged.iter().map(|(a, b)| b - a).sum();
    let focus_remote: Vec<_> = focus_spans(&history.focus, window, history.generated_at, None)
        .into_iter()
        .filter_map(|(offset, length, target)| match target {
            Focus::Remote(key) => Some(json!([offset, length, key.selector()])),
            _ => None,
        })
        .collect();
    json!({"v": 1, "version": history.version, "window": window.day, "t0": window.start,
        "window_end": window.end, "generated_at": history.generated_at, "summary": {
            "from": 0, "to": window.end - window.start, "sessions": sessions.len(),
            "by_status": by_status.iter().enumerate().map(|(i, ms)| (i.to_string(), json!(ms))).collect::<serde_json::Map<_, _>>(),
            "attention_union": union, "attention_fanout": fanout, "suspect_lanes": 0, "suspect": 0 },
        "lanes": lanes, "activity": activity_spans(&history.activity, window, history.generated_at), "focus_remote": focus_remote, "totals": {"tok_in": totals[0], "tok_out": totals[1], "tok_cache_read": totals[2], "tok_cache_create": totals[3], "cost_usd": usd(cost),
            "spend_usd": routed(routes[Route::Metered as usize]), "plan_usd": routed(routes[Route::Plan as usize]),
            "unpriced_models": {"plan": unpriced[Route::Plan as usize], "metered": unpriced[Route::Metered as usize]},
            "plan": {"limits": limits, "unattributed": shares.unattributed},
            "prices_fetched_at": prices.map(|p| p.fetched_at)},
        "detail": {"sessions": sessions, "agents": agent_detail} })
}

#[cfg(feature = "attention")]
fn who_json(who: &crate::model::operator::Who) -> String {
    match who {
        crate::model::operator::Who::Local(key) => {
            let (pid, starttime, _) = key.parts();
            format!("{pid}:{starttime}")
        }
        crate::model::operator::Who::Remote(key) => key.selector(),
    }
}

#[cfg(feature = "attention")]
fn ctx_json(ctx: &crate::model::operator::Ctx) -> Value {
    use crate::model::operator::Ctx;
    match ctx {
        Ctx::Session(who) => json!(["session", who_json(who)]),
        Ctx::Project(path) => json!(["project", path.to_string_lossy()]),
        Ctx::Elsewhere => json!(["elsewhere"]),
    }
}

#[cfg(feature = "attention")]
pub fn operator_json(rows: &[crate::model::operator::OperatorRow], window: &Window) -> Value {
    use crate::model::operator::{OperatorRow, Reason};
    let mut contexts = Vec::new();
    let mut switches = Vec::new();
    let mut recovery = Vec::new();
    let mut away = Vec::new();
    let clipped = |start: i64, end: i64| {
        let (a, b) = (start.max(window.start), end.min(window.end));
        (b > a).then_some((a, b))
    };
    for row in rows {
        match row {
            OperatorRow::Context { start, end, ctx } => {
                if let Some((a, b)) = clipped(*start, *end) {
                    contexts.push((a, json!([a - window.start, b - a, ctx_json(ctx)])));
                }
            }
            OperatorRow::Switch {
                at,
                from,
                to,
                reason,
            } => {
                if *at >= window.start && *at < window.end {
                    let reason = match reason {
                        Reason::Session => "session",
                        Reason::Project => "project",
                        Reason::Resumed => "resumed",
                    };
                    switches.push((
                        *at,
                        json!([at - window.start, ctx_json(from), ctx_json(to), reason]),
                    ));
                }
            }
            OperatorRow::Recovery { start, end } => {
                if let Some((a, b)) = clipped(*start, *end) {
                    recovery.push((a, json!([a - window.start, b - a])));
                }
            }
            OperatorRow::Away { start, end } => {
                if let Some((a, b)) = clipped(*start, *end) {
                    away.push((a, json!([a - window.start, b - a])));
                }
            }
        }
    }
    let ordered = |mut spans: Vec<(i64, Value)>| -> Vec<Value> {
        spans.sort_by_key(|(at, _)| *at);
        spans.into_iter().map(|(_, value)| value).collect()
    };
    json!({"contexts": ordered(contexts), "switches": ordered(switches), "recovery": ordered(recovery), "away": ordered(away)})
}
