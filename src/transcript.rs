//! Shared transcript line reader.

use crate::model::events::{Event, EventKind};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader, Seek, SeekFrom},
    path::Path,
    sync::OnceLock,
};

const FILE_LIMIT: u64 = 64 * 1024 * 1024;
const LINE_LIMIT: usize = 1024 * 1024;

pub fn safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
}

pub fn epoch(value: &Value) -> Option<i64> {
    value.as_i64().or_else(|| {
        chrono::DateTime::parse_from_rfc3339(value.as_str()?)
            .ok()
            .map(|t| t.timestamp_millis())
    })
}

const COMMAND_CHARS: usize = 300;
const DESCRIPTION_CHARS: usize = 200;

fn clip(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

fn redact(command: &str) -> String {
    redact_url_credentials(&redact_headers(&redact_secret_flags(&redact_assignments(
        command,
    ))))
}

const SECRET_WORDS: [&str; 8] = [
    "token",
    "secret",
    "pass",
    "key",
    "authorization",
    "credential",
    "bearer",
    "cookie",
];

fn secret_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    SECRET_WORDS.iter().any(|word| lower.contains(word))
}

fn opens_word(chars: &[char], at: usize) -> bool {
    at == 0
        || chars[at - 1].is_whitespace()
        || matches!(
            chars[at - 1],
            '\'' | '"' | '(' | ';' | '&' | '|' | '`' | '{'
        )
}

fn value_end(chars: &[char], from: usize) -> usize {
    let Some(&first) = chars.get(from) else {
        return from;
    };
    if first == '\'' || first == '"' {
        return chars[from + 1..]
            .iter()
            .position(|c| *c == first)
            .map_or(chars.len(), |n| from + n + 2);
    }
    chars[from..]
        .iter()
        .position(|c| c.is_whitespace() || matches!(c, '\'' | '"' | ';' | '&' | '|' | ')'))
        .map_or(chars.len(), |n| from + n)
}

fn redact_secret_flags(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    while at < chars.len() {
        let flag = chars[at] == '-' && chars.get(at + 1) == Some(&'-') && opens_word(&chars, at);
        if !flag {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let name_end = chars[at + 2..]
            .iter()
            .position(|c| !(c.is_ascii_alphanumeric() || *c == '_' || *c == '-'))
            .map_or(chars.len(), |n| at + 2 + n);
        let name: String = chars[at + 2..name_end].iter().collect();
        if chars.get(name_end) != Some(&'=') || !secret_name(&name) {
            out.extend(&chars[at..name_end]);
            at = name_end;
            continue;
        }
        out.extend(&chars[at..=name_end]);
        out.push('…');
        at = value_end(&chars, name_end + 1);
    }
    out
}

fn redact_headers(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let lower: Vec<char> = command.to_lowercase().chars().collect();
    if lower.len() != chars.len() {
        return command.to_owned();
    }
    let starts = |at: usize, needle: &str| {
        lower[at..]
            .iter()
            .take(needle.chars().count())
            .copied()
            .eq(needle.chars())
    };
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    while at < chars.len() {
        let header = starts(at, "authorization:");
        let bearer = starts(at, "bearer ");
        if !header && !bearer {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        let label_len = if header { 14 } else { 7 };
        out.extend(&chars[at..at + label_len]);
        out.push('…');
        let rest = at + label_len;
        at = if header {
            chars[rest..]
                .iter()
                .position(|c| matches!(c, '\'' | '"' | '\n'))
                .map_or(chars.len(), |n| rest + n)
        } else {
            value_end(&chars, rest)
        };
    }
    out
}

fn redact_url_credentials(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    while at < chars.len() {
        out.push(chars[at]);
        at += 1;
        let scheme_end = at >= 3 && chars[at - 3..at] == [':', '/', '/'];
        if !scheme_end {
            continue;
        }
        let authority_end = chars[at..]
            .iter()
            .position(|c| c.is_whitespace() || matches!(c, '/' | '\'' | '"'))
            .map_or(chars.len(), |n| at + n);
        let Some(at_sign) = chars[at..authority_end].iter().rposition(|c| *c == '@') else {
            continue;
        };
        out.push('…');
        at += at_sign;
    }
    out
}

fn redact_assignments(command: &str) -> String {
    let chars: Vec<char> = command.chars().collect();
    let mut out = String::with_capacity(command.len());
    let mut at = 0;
    while at < chars.len() {
        let word_start = opens_word(&chars, at);
        let name_start = at;
        let name_end = chars[at..]
            .iter()
            .position(|c| !(c.is_ascii_alphanumeric() || *c == '_'))
            .map_or(chars.len(), |n| at + n);
        let named =
            name_end > at && !chars[at].is_ascii_digit() && chars.get(name_end) == Some(&'=');
        let quoted_start = at > 0 && matches!(chars[at - 1], '\'' | '"');
        let secret_in_quotes =
            !quoted_start || secret_name(&chars[at..name_end].iter().collect::<String>());
        if !(word_start && named && secret_in_quotes) {
            out.push(chars[at]);
            at += 1;
            continue;
        }
        out.extend(&chars[at..=name_end]);
        out.push('…');
        at = name_end + 1;
        let enclosing = name_start
            .checked_sub(1)
            .and_then(|before| chars.get(before))
            .copied()
            .filter(|c| matches!(c, '\'' | '"'));
        let mut quote = None;
        let mut depth = 0usize;
        while let Some(&c) = chars.get(at) {
            if quote.is_none() && depth == 0 && (Some(c) == enclosing || matches!(c, ';' | ')')) {
                break;
            }
            match quote {
                Some(open) => {
                    if c == open {
                        quote = None;
                    }
                }
                None if c == '\'' || c == '"' => quote = Some(c),
                None if c == '(' => depth += 1,
                None if c == ')' => depth = depth.saturating_sub(1),
                None if c.is_whitespace() && depth == 0 => break,
                None => {}
            }
            at += 1;
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CallDetail {
    pub command: String,
    pub description: String,
    pub category: String,
}

fn patterns() -> &'static crate::config::ServerPatterns {
    static PATTERNS: OnceLock<crate::config::ServerPatterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        crate::config::server_patterns().unwrap_or_else(|error| {
            eprintln!("switchboard: server commands use defaults, config unreadable: {error}");
            Default::default()
        })
    })
}

fn server(command: &str) -> bool {
    let patterns = patterns();
    crate::model::commands::server(command, &patterns.server, &patterns.work)
}

fn timer(command: &str) -> bool {
    crate::model::commands::timer(command)
}

pub fn tracked_command(command: &str) -> bool {
    !timer(command) && !server(command)
}

pub fn bash_detail(command: &str, description: &str) -> CallDetail {
    CallDetail {
        command: clip(&redact(command), COMMAND_CHARS),
        description: clip(description, DESCRIPTION_CHARS),
        category: crate::model::commands::category(command, &patterns().wrapper),
    }
}

pub fn task_command(raw: &str) -> String {
    clip(&redact(raw.trim()), COMMAND_CHARS)
}

pub fn raw_lines(path: &Path, from: u64, mut each: impl FnMut(Value)) -> u64 {
    let Ok(file) = File::open(path) else {
        return from;
    };
    let Ok(meta) = file.metadata() else {
        return from;
    };
    if !meta.is_file() {
        return from;
    }
    let len = meta.len();
    let from = if len < from { 0 } else { from };
    if len - from > FILE_LIMIT {
        return len;
    }
    let mut reader = BufReader::new(file);
    if reader.seek(SeekFrom::Start(from)).is_err() {
        return from;
    }
    let mut consumed = 0;
    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        let Ok(n) = reader.read_until(b'\n', &mut bytes) else {
            break;
        };
        if n == 0 || bytes.last() != Some(&b'\n') {
            break;
        }
        consumed += n as u64;
        if bytes.len() > LINE_LIMIT {
            continue;
        }
        if let Ok(value) = serde_json::from_slice::<Value>(&bytes) {
            each(value);
        }
    }
    from + consumed
}

pub fn tool_calls(
    segments: &crate::model::bursts::Segments,
    details: &std::collections::HashMap<String, CallDetail>,
    skip: &std::collections::HashSet<String>,
    session: &str,
    writer: &str,
) -> Vec<crate::model::events::ToolCall> {
    segments
        .calls
        .iter()
        .filter(|call| !skip.contains(&call.id))
        .filter_map(|call| {
            let end = call.end?;
            let detail = details.get(&call.id).cloned().unwrap_or_default();
            Some(crate::model::events::ToolCall {
                session: session.into(),
                writer: writer.into(),
                id: call.id.clone(),
                start: call.start,
                end,
                command: detail.command,
                description: detail.description,
                category: if detail.category.is_empty() {
                    "?".into()
                } else {
                    detail.category
                },
            })
        })
        .collect()
}

pub fn call_events(
    segments: &crate::model::bursts::Segments,
    details: &std::collections::HashMap<String, CallDetail>,
    skip: &std::collections::HashSet<String>,
    writer: &Writer,
    now: i64,
) -> Vec<Event> {
    tool_calls(segments, details, skip, writer.session, writer.id)
        .into_iter()
        .map(|call| Event {
            at: now,
            kind: EventKind::ToolCallObserved(call),
        })
        .collect()
}

pub struct Writer<'a> {
    pub key: crate::model::agents::AgentKey,
    pub session: &'a str,
    pub id: &'a str,
    pub label: Option<&'a str>,
}

pub fn segment_events(
    entries: &[crate::model::bursts::Entry],
    previous: &crate::model::bursts::Segments,
    writer: &Writer,
    now: i64,
) -> (crate::model::bursts::Segments, Vec<Event>) {
    use crate::model::events::{ChildKind, ChildObservation, ToolWait};
    let next = crate::model::bursts::segment(entries, now);
    let last = next.last.unwrap_or_default();
    let mut out = Vec::new();
    if let Some(label) = writer.label {
        for burst in &next.bursts {
            let open = burst.end.is_none();
            let in_flight = open && next.in_flight;
            let seen = previous.bursts.contains(burst);
            if seen
                && !(open && (next.last != previous.last || next.in_flight != previous.in_flight))
            {
                continue;
            }
            out.push(Event {
                at: now,
                kind: EventKind::ChildObserved(ChildObservation {
                    key: writer.key,
                    session: writer.session.into(),
                    id: writer.id.into(),
                    label: label.into(),
                    start: burst.start,
                    last_activity: burst.end.unwrap_or(last.max(burst.start)),
                    end: burst.end,
                    blocking: false,
                    in_flight,
                    kind: ChildKind::Plain,
                }),
            });
        }
    }
    for wait in next
        .waits
        .iter()
        .filter(|wait| !previous.waits.contains(wait))
    {
        out.push(Event {
            at: now,
            kind: EventKind::ToolWaitObserved(ToolWait {
                key: writer.key,
                session: writer.session.into(),
                writer: writer.id.into(),
                start: wait.start,
                end: wait.end,
            }),
        });
    }
    (next, out)
}

#[derive(Default)]
pub(crate) struct Segmented {
    entries: Vec<crate::model::bursts::Entry>,
    emitted: crate::model::bursts::Segments,
    details: HashMap<String, crate::transcript::CallDetail>,
    sent: HashSet<String>,
}

const SEGMENT_ENTRY_LIMIT: usize = 500_000;

impl Segmented {
    pub(crate) fn resegment(
        &mut self,
        fresh: Vec<crate::model::bursts::Entry>,
        fresh_details: Vec<(String, crate::transcript::CallDetail)>,
        writer: &Writer,
        at: i64,
    ) -> Vec<Event> {
        let open = self
            .emitted
            .bursts
            .last()
            .is_some_and(|burst| burst.end.is_none())
            || self.emitted.waits.iter().any(|wait| wait.end.is_none())
            || self.emitted.calls.iter().any(|call| call.end.is_none());
        if fresh.is_empty() && !open {
            return Vec::new();
        }
        self.entries.extend(fresh);
        self.details.extend(fresh_details);
        if self.entries.len() > SEGMENT_ENTRY_LIMIT {
            let excess = self.entries.len() - SEGMENT_ENTRY_LIMIT;
            self.entries.drain(..excess);
        }
        let (next, mut events) = segment_events(&self.entries, &self.emitted, writer, at);
        let calls = call_events(&next, &self.details, &self.sent, writer, at);
        self.sent.extend(
            next.calls
                .iter()
                .filter(|call| call.end.is_some())
                .map(|call| call.id.clone()),
        );
        events.extend(calls);
        self.emitted = next;
        if let Some(watermark) = crate::model::bursts::keep_from(&self.entries, at) {
            self.entries.retain(|entry| entry.at >= watermark);
        }
        let listed: HashSet<&str> = self
            .entries
            .iter()
            .filter_map(|entry| match &entry.mark {
                crate::model::bursts::Mark::ToolUse { id, .. } => Some(id.as_str()),
                _ => None,
            })
            .collect();
        self.details.retain(|id, _| listed.contains(id.as_str()));
        self.sent.retain(|id| listed.contains(id.as_str()));
        events
    }
}
