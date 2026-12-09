//! `switchboard history rebuild`: rebuilds the stored subagent and tool-wait rows from transcripts.

use crate::{
    children::Closed,
    claude::transcript::{agent_label, agent_transcripts, call_details, entries, lines},
    model::bursts::{Entry, segment},
    settled::{ClosedWait, Settled},
    transcript::{CallDetail, tool_calls},
};
use rusqlite::{Connection, params};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

const TOOL_WAIT_KIND: u8 = 14;

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub sessions: usize,
    pub children: usize,
    pub workers: usize,
    pub bursts: usize,
    pub waits: usize,
    pub calls: usize,
    pub missing: usize,
}

fn index(projects: &Path) -> HashMap<String, PathBuf> {
    let mut out = HashMap::new();
    let Ok(dirs) = std::fs::read_dir(projects) else {
        return out;
    };
    for project in dirs.filter_map(Result::ok).map(|entry| entry.path()) {
        let Ok(files) = std::fs::read_dir(&project) else {
            continue;
        };
        for file in files.filter_map(Result::ok).map(|entry| entry.path()) {
            let Some(session) = file
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".jsonl"))
            else {
                continue;
            };
            out.insert(session.to_owned(), project.clone());
        }
    }
    out
}

fn workers(subagents: &Path) -> HashSet<String> {
    let Ok(runs) = std::fs::read_dir(subagents.join("workflows")) else {
        return HashSet::new();
    };
    runs.filter_map(Result::ok)
        .flat_map(|run| agent_transcripts(&run.path()))
        .map(|(id, _)| id)
        .collect()
}

fn read(path: &Path) -> Vec<Entry> {
    read_with_details(path).0
}

fn read_with_details(path: &Path) -> (Vec<Entry>, HashMap<String, CallDetail>) {
    let mut found = Vec::new();
    let mut details = HashMap::new();
    lines(path, 0, |value| {
        found.extend(entries(&value));
        details.extend(call_details(&value));
    });
    (found, details)
}

fn closed_calls(
    found: &[Entry],
    details: &HashMap<String, CallDetail>,
    now: i64,
    session: &str,
    writer: &str,
) -> Vec<crate::model::events::ToolCall> {
    tool_calls(
        &segment(found, now),
        details,
        &HashSet::new(),
        session,
        writer,
    )
}

pub fn rebuild(conn: &mut Connection, projects: &Path, now: i64) -> rusqlite::Result<Report> {
    let mut legacy: HashMap<String, Vec<String>> = HashMap::new();
    let rows = conn
        .prepare("SELECT DISTINCT session, id FROM subagents WHERE legacy = 1")?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for (session, id) in rows {
        legacy.entry(session).or_default().push(id);
    }
    let mut sessions: HashSet<String> = conn
        .prepare("SELECT DISTINCT session FROM runs WHERE session != ''")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    sessions.extend(legacy.keys().cloned());
    let waited: Vec<String> = conn
        .prepare("SELECT DISTINCT session FROM tool_waits")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    sessions.extend(waited);
    let called: Vec<String> = conn
        .prepare("SELECT DISTINCT session FROM tool_calls")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    sessions.extend(called);
    let found = index(projects);
    let mut report = Report::default();
    conn.execute(
        "DELETE FROM events WHERE kind = ?1",
        params![TOOL_WAIT_KIND],
    )?;
    let mut sessions: Vec<_> = sessions.into_iter().collect();
    sessions.sort();
    for session in sessions {
        let Some(project) = found.get(&session) else {
            continue;
        };
        report.sessions += 1;
        conn.execute(
            "DELETE FROM tool_waits WHERE session = ?1",
            params![session],
        )?;
        conn.execute(
            "DELETE FROM tool_calls WHERE session = ?1",
            params![session],
        )?;
        let (root, root_details) = read_with_details(&project.join(format!("{session}.jsonl")));
        let mut tool_waits = closed_waits(&root, now, &session, "");
        let subagents = project.join(&session).join("subagents");
        let mut calls = closed_calls(&root, &root_details, now, &session, "");
        for (id, path) in agent_transcripts(&subagents) {
            let (found, details) = read_with_details(&path);
            tool_waits.extend(closed_waits(&found, now, &session, &id));
            calls.extend(closed_calls(&found, &details, now, &session, &id));
        }
        super::write_calls(conn, &calls)?;
        report.calls += calls.len();
        report.waits += tool_waits.len();
        super::write_settled(
            conn,
            &Settled {
                tool_waits,
                ..Settled::default()
            },
        )?;
        let in_workflows = workers(&subagents);
        for id in legacy.get(&session).into_iter().flatten() {
            let path = subagents.join(format!("agent-{id}.jsonl"));
            if !path.exists() && in_workflows.contains(id) {
                conn.execute(
                    "UPDATE subagents SET legacy = 0 WHERE session = ?1 AND id = ?2",
                    params![session, id],
                )?;
                report.workers += 1;
                continue;
            }
            let found = read(&path);
            if found.is_empty() {
                continue;
            }
            let label = agent_label(&subagents, id);
            let out = segment(&found, now);
            let last = out.last.unwrap_or_default();
            let bursts: Vec<_> = out
                .bursts
                .iter()
                .map(|burst| Closed {
                    session: session.clone(),
                    id: id.clone(),
                    label: label.clone(),
                    start: burst.start,
                    end: burst.end.unwrap_or(last.max(burst.start)),
                    suspect: false,
                })
                .collect();
            report.children += 1;
            report.bursts += bursts.len();
            super::write(conn, &bursts)?;
            if !bursts.is_empty() {
                conn.execute(
                    "DELETE FROM subagents WHERE session = ?1 AND id = ?2 AND legacy = 1",
                    params![session, id],
                )?;
            }
        }
    }
    let left: i64 = conn.query_row(
        "SELECT count(*) FROM subagents WHERE legacy = 1",
        params![],
        |row| row.get(0),
    )?;
    report.missing = usize::try_from(left).unwrap_or(0);
    Ok(report)
}

fn closed_waits(found: &[Entry], now: i64, session: &str, writer: &str) -> Vec<ClosedWait> {
    segment(found, now)
        .waits
        .into_iter()
        .filter_map(|wait| {
            Some(ClosedWait {
                session: session.into(),
                writer: writer.into(),
                start: wait.start,
                end: wait.end?,
            })
        })
        .collect()
}
