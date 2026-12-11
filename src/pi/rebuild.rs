use crate::{
    children::Closed,
    harness::Harness,
    history::rebuild::Report,
    model::{bursts::segment, events::EventKind},
    pi::{paths, read_child},
    process::ProcessKey,
    settled::{ClosedWait, Settled},
    transcript::{safe_id, tool_calls},
};
use rusqlite::{Connection, params};
use std::{collections::HashSet, path::Path};

pub fn rebuild(
    conn: &mut Connection,
    base: &Path,
    now: i64,
    report: &mut Report,
) -> rusqlite::Result<()> {
    let sessions: Vec<String> = conn
        .prepare("SELECT session FROM harness_sessions WHERE harness = ?1 ORDER BY session")?
        .query_map(params![Harness::Pi.name()], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for session in sessions.iter().filter(|session| safe_id(session)) {
        let Some(transcript) = paths::transcript(base, session, None) else {
            continue;
        };
        let children = paths::children(&transcript);
        if children.is_empty() {
            continue;
        }
        report.sessions += 1;
        let key = crate::history::session_process(conn, session)?;
        for (id, path) in children {
            child(conn, session, &id, &path, key, now, report)?;
        }
    }
    Ok(())
}

fn child(
    conn: &mut Connection,
    session: &str,
    id: &str,
    path: &Path,
    key: Option<ProcessKey>,
    now: i64,
    report: &mut Report,
) -> rusqlite::Result<()> {
    let unknown = ProcessKey {
        pid: 0,
        starttime: 0,
        boot: 0,
    };
    let found = read_child(path, key.unwrap_or(unknown), session, id);
    let out = segment(&found.entries, now);
    let last = out.last.unwrap_or_default();
    let bursts: Vec<_> = out
        .bursts
        .iter()
        .map(|burst| Closed {
            session: session.into(),
            id: id.into(),
            label: found.label.clone(),
            start: burst.start,
            end: burst.end.unwrap_or(last.max(burst.start)),
            suspect: false,
            kind: crate::model::events::ChildKind::Plain,
        })
        .collect();
    let calls = tool_calls(&out, &found.details, &HashSet::new(), session, id);
    let tool_waits: Vec<_> = out
        .waits
        .iter()
        .filter_map(|wait| {
            Some(ClosedWait {
                session: session.into(),
                writer: id.into(),
                start: wait.start,
                end: wait.end?,
            })
        })
        .collect();
    let usage: Vec<_> = found
        .usage
        .into_iter()
        .filter(|_| key.is_some())
        .filter_map(|event| match event.kind {
            EventKind::Usage(usage) => Some((event.at, usage)),
            _ => None,
        })
        .collect();
    report.children += 1;
    report.bursts += bursts.len();
    report.calls += calls.len();
    report.waits += tool_waits.len();
    crate::history::write(conn, &bursts)?;
    crate::history::write_calls(conn, &calls)?;
    crate::history::write_usage(conn, &usage)?;
    crate::history::write_settled(
        conn,
        &Settled {
            tool_waits,
            ..Settled::default()
        },
    )
}
