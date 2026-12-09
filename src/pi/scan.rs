//! pi transcript scanning.

use crate::{
    backfill::{self, BackfillRequest},
    harness::Harness,
    model::{agents::AgentKey, events::Event, live::Target},
    pi::{claude_line, paths, usage},
    scan::Scanner,
    transcript::{Segmented, Writer, call_details, entries, raw_lines, safe_id, slim},
};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
};

#[derive(Default)]
pub struct Transcripts {
    sessions: HashMap<AgentKey, String>,
    paths: HashMap<String, PathBuf>,
    cursors: HashMap<PathBuf, u64>,
    segmented: HashMap<PathBuf, Segmented>,
}

fn modified(path: &Path) -> Option<i64> {
    let time = std::fs::metadata(path).ok()?.modified().ok()?;
    Some(time.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis() as i64)
}

fn wants_backfill(markers: Option<&Path>, session: &str, path: &Path) -> bool {
    let Some(markers) = markers else {
        return true;
    };
    backfill::full_needed(
        backfill::read_marker(markers, session),
        modified(path),
        None,
    )
}

impl Transcripts {
    // The hook reports a child's span, so a live child transcript gives only its usage,
    // tool waits and tool calls.
    fn child(
        &mut self,
        key: AgentKey,
        session: &str,
        id: &str,
        path: &Path,
        first: bool,
        at: i64,
    ) -> Vec<Event> {
        let mut out = Vec::new();
        let from = match self.cursors.get(path) {
            Some(cursor) => *cursor,
            None if first => std::fs::metadata(path).map_or(0, |meta| meta.len()),
            None => 0,
        };
        let prefix = format!("{id}:");
        let mut fresh = Vec::new();
        let mut details = Vec::new();
        let end = raw_lines(path, from, |value| {
            if let Some(event) = key
                .process()
                .and_then(|key| usage(&value, key, session, &prefix))
            {
                out.push(event);
            }
            let Some(line) = claude_line(&value) else {
                return;
            };
            let line = slim(line);
            fresh.extend(entries(&line));
            details.extend(call_details(&line));
        });
        self.cursors.insert(path.to_path_buf(), end);
        let writer = Writer {
            key,
            session,
            id,
            label: None,
        };
        let state = self.segmented.entry(path.to_path_buf()).or_default();
        out.extend(state.resegment(fresh, details, &writer, at));
        out
    }
}

impl Scanner {
    // Like the Claude scan: the live loop reads only lines written after first sight, and a
    // backfill subprocess reads the rest.
    pub fn pi(&mut self, base: &Path, roots: &[Target], at: i64) -> Vec<Event> {
        let mut out = Vec::new();
        let mut tracked = HashSet::new();
        for root in roots.iter().filter(|r| r.harness == Harness::Pi) {
            let Some(session) = root.session.as_ref().filter(|id| safe_id(id)) else {
                continue;
            };
            let first = self.pi.sessions.get(&root.key) != Some(session);
            if first {
                self.pi.sessions.insert(root.key, session.clone());
            }
            let path = match self.pi.paths.get(session) {
                Some(path) if path.is_file() => path.clone(),
                _ => {
                    let Some(path) = paths::transcript(base, session, root.cwd.as_deref()) else {
                        continue;
                    };
                    self.pi.paths.insert(session.clone(), path.clone());
                    path
                }
            };
            tracked.insert(path.clone());
            if first
                && let Some(key) = root.key.process()
                && wants_backfill(self.markers.as_deref(), session, &path)
            {
                self.backfills.push(BackfillRequest {
                    key,
                    session: session.clone(),
                    dir: path.clone(),
                    run: None,
                });
            }
            let from = match self.pi.cursors.get(&path) {
                Some(cursor) => *cursor,
                None if first => std::fs::metadata(&path).map_or(0, |meta| meta.len()),
                None => 0,
            };
            let mut fresh = Vec::new();
            let mut details = Vec::new();
            let end = raw_lines(&path, from, |value| {
                let Some(line) = claude_line(&value) else {
                    return;
                };
                let line = slim(line);
                fresh.extend(entries(&line));
                details.extend(call_details(&line));
            });
            self.pi.cursors.insert(path.clone(), end);
            let writer = Writer {
                key: root.key,
                session,
                id: "",
                label: None,
            };
            let state = self.pi.segmented.entry(path.clone()).or_default();
            out.extend(state.resegment(fresh, details, &writer, at));
            for (id, child) in paths::children(&path) {
                tracked.insert(child.clone());
                out.extend(self.pi.child(root.key, session, &id, &child, first, at));
            }
        }
        self.pi.sessions.retain(|key, session| {
            roots
                .iter()
                .any(|r| r.key == *key && r.session.as_ref() == Some(session))
        });
        self.pi.paths.retain(|_, path| tracked.contains(path));
        self.pi.cursors.retain(|path, _| tracked.contains(path));
        self.pi.segmented.retain(|path, _| tracked.contains(path));
        out
    }
}
