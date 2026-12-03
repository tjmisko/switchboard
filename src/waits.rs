//! Tool and permission waits aggregated by command category.

use crate::{model::events::ToolCall, view::Window};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};

const LONGEST: usize = 5;
const UNKNOWN_PROJECT: &str = "(unknown)";

#[derive(Debug, Default)]
pub struct Inputs {
    pub calls: Vec<ToolCall>,
    pub permission: Vec<(String, String, i64, i64)>,
    pub projects: HashMap<String, String>,
}

#[derive(Default)]
struct Category {
    ms: i64,
    runs: u64,
    projects: BTreeMap<String, i64>,
    longest: Vec<(i64, i64, String, String, String)>,
}

fn merged(mut spans: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    spans.sort_unstable();
    let mut out: Vec<(i64, i64)> = Vec::new();
    for (start, end) in spans {
        match out.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

fn net_ms(start: i64, end: i64, permission: &[(i64, i64)]) -> i64 {
    let held: i64 = permission
        .iter()
        .map(|(from, to)| (to.min(&end) - from.max(&start)).max(0))
        .sum();
    (end - start - held).max(0)
}

pub fn summarize(window: &Window, inputs: &Inputs) -> Value {
    let mut by_writer: HashMap<(&str, &str), Vec<(i64, i64)>> = HashMap::new();
    for (session, writer, start, end) in &inputs.permission {
        by_writer
            .entry((session, writer))
            .or_default()
            .push((*start, *end));
    }
    let by_writer: HashMap<_, _> = by_writer
        .into_iter()
        .map(|(key, spans)| (key, merged(spans)))
        .collect();
    let mut categories: BTreeMap<&str, Category> = BTreeMap::new();
    let mut total = 0;
    for call in &inputs.calls {
        let start = call.start.max(window.start);
        let end = call.end.min(window.end);
        if start >= end {
            continue;
        }
        let held = by_writer.get(&(call.session.as_str(), call.writer.as_str()));
        let ms = net_ms(start, end, held.map_or(&[][..], Vec::as_slice));
        total += ms;
        let project = inputs
            .projects
            .get(&call.session)
            .filter(|project| !project.is_empty())
            .map_or(UNKNOWN_PROJECT, String::as_str);
        let category = categories.entry(call.category.as_str()).or_default();
        category.ms += ms;
        category.runs += 1;
        *category.projects.entry(project.into()).or_default() += ms;
        category.longest.push((
            ms,
            start,
            call.session.clone(),
            call.writer.clone(),
            call.command.clone(),
        ));
        category
            .longest
            .sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        category.longest.truncate(LONGEST);
    }
    let mut ordered: Vec<_> = categories.into_iter().collect();
    ordered.sort_by(|a, b| b.1.ms.cmp(&a.1.ms).then(a.0.cmp(b.0)));
    let categories: Vec<_> = ordered
        .into_iter()
        .map(|(name, category)| {
            let mut projects: Vec<_> = category.projects.into_iter().collect();
            projects.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let projects: Vec<_> = projects
                .into_iter()
                .map(|(project, ms)| json!({"project": project, "ms": ms}))
                .collect();
            let longest: Vec<_> = category
                .longest
                .into_iter()
                .map(|(ms, start, session, writer, command)| {
                    json!({"session": session, "writer": writer, "start": start, "ms": ms, "command": command})
                })
                .collect();
            json!({"category": name, "ms": category.ms, "runs": category.runs, "projects": projects, "longest": longest})
        })
        .collect();
    json!({
        "window": {"day": window.day, "start": window.start, "end": window.end},
        "total_ms": total,
        "categories": categories,
    })
}
