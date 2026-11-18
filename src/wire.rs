use crate::model::status::Status;
use crate::{
    model::agents::AgentKey,
    model::events::{Action, Background, ChildObservation, Event, EventKind, Hook, ToolCall, ToolWait, Usage},
    harness::Harness,
    process::Process,
};
use std::{
    io,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::PathBuf,
};

pub const MAX_RECORD: usize = 65536;
/// Receive buffer for the hooks socket, so a backfill burst queues instead of failing.
pub const RECEIVE_BUFFER: usize = 4 << 20;

/// An unbound datagram socket that can send any record. macOS limits a
/// datagram to the sender's send buffer, 2 KiB by default.
pub fn record_sender() -> io::Result<std::os::unix::net::UnixDatagram> {
    let socket = std::os::unix::net::UnixDatagram::unbound()?;
    rustix::net::sockopt::set_socket_send_buffer_size(&socket, MAX_RECORD + 1024)?;
    Ok(socket)
}

/// Send one record, retrying for up to `patience` while the receiver's queue is
/// full. Linux blocks a full blocking send; macOS fails it with ENOBUFS.
pub fn send_record(
    socket: &std::os::unix::net::UnixDatagram,
    bytes: &[u8],
    target: &std::path::Path,
    patience: std::time::Duration,
) -> io::Result<()> {
    let deadline = std::time::Instant::now() + patience;
    loop {
        let error = match socket.send_to(bytes, target) {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        let full = error.kind() == io::ErrorKind::WouldBlock
            || error.raw_os_error() == Some(rustix::io::Errno::NOBUFS.raw_os_error());
        if !full || std::time::Instant::now() >= deadline {
            return Err(error);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid switchboard record")
}

fn key(out: &mut Vec<u8>, key: AgentKey) {
    out.extend(key.to_bytes());
}

fn field(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) -> io::Result<()> {
    let len = u16::try_from(bytes.len()).map_err(|_| invalid())?;
    out.push(tag);
    out.extend(len.to_le_bytes());
    out.extend(bytes);
    Ok(())
}

pub const USAGE_KIND: u8 = 6;

pub fn encode(event: &Event) -> io::Result<Vec<u8>> {
    let kind = match event.kind {
        EventKind::ProcessDetect(_) | EventKind::ReportedDetect { .. } => 0,
        EventKind::ProcessDeath(_) | EventKind::ReportedEnd { .. } => 1,
        EventKind::SessionStart { .. } => 2,
        EventKind::Hook(_) => 3,
        EventKind::Tick => 4,
        EventKind::ChildObserved(_) => 5,
        EventKind::Usage(_) => USAGE_KIND,
        EventKind::Activity { .. } => 7,
        EventKind::ProcessSuspend { .. } => 8,
        EventKind::AttentionAnswered(_) => 9,
        EventKind::WorkflowObserved { .. } => 10,
        EventKind::WorkerObserved { .. } => 11,
        EventKind::SessionSnapshot(_) => 12,
        EventKind::ShellsGone(_) => 13,
        EventKind::ToolWaitObserved(_) => 14,
        EventKind::ToolCallObserved(_) => 15,
        EventKind::BlockSighting(_) => return Err(invalid()),
        EventKind::Placement(_)
        | EventKind::Named { .. }
        | EventKind::StatusClaims(_)
        | EventKind::Focus(_)
        | EventKind::Provided(_) => {
            return Err(invalid());
        }
    };
    let mut out = vec![1, kind];
    out.extend(event.at.to_le_bytes());
    match &event.kind {
        EventKind::ReportedDetect { source, serial, cwd } => {
            key(&mut out, AgentKey::Reported { serial: *serial });
            out.extend(0i32.to_le_bytes());
            out.extend(0i32.to_le_bytes());
            out.push(3);
            out.push(crate::sys::ProcState::Sleeping.to_char() as u8);
            if let Some(cwd) = cwd {
                field(&mut out, 1, cwd.as_os_str().as_bytes())?;
            }
            field(&mut out, 2, source.as_str().as_bytes())?;
        }
        EventKind::ProcessDetect(p) => {
            key(&mut out, AgentKey::Process(p.process_key()));
            out.extend(p.ppid.to_le_bytes());
            out.extend(p.tty.to_le_bytes());
            out.push(match p.harness {
                Harness::Claude => 0,
                Harness::Codex => 1,
                Harness::Pi => 2,
                Harness::External(_) => 3,
            });
            out.push(p.state.to_char() as u8);
            if let Some(cwd) = &p.cwd {
                field(&mut out, 1, cwd.as_os_str().as_bytes())?;
            }
            if let Harness::External(source) = &p.harness {
                field(&mut out, 2, source.as_str().as_bytes())?;
            }
        }
        EventKind::ProcessDeath(k) | EventKind::ShellsGone(k) => key(&mut out, AgentKey::Process(*k)),
        EventKind::ReportedEnd { serial } => key(&mut out, AgentKey::Reported { serial: *serial }),
        EventKind::SessionStart { key: k, session } => {
            key(&mut out, *k);
            field(&mut out, 2, session.as_bytes())?;
        }
        EventKind::Hook(h) => {
            out.push(u8::from(h.key.is_some()));
            if let Some(k) = h.key {
                key(&mut out, k);
            }
            out.push(match h.action {
                Action::SessionStart => 0,
                Action::SessionEnd => 1,
                Action::RunStart => 2,
                Action::RunEnd => 3,
                Action::RunFailed => 4,
                Action::AttentionRaise => 5,
                Action::AttentionClear => 6,
                Action::Rescan => 7,
                Action::ToolStart => 8,
                Action::RunLimited => 9,
            });
            out.push(u8::from(h.user_input));
            field(&mut out, 2, h.session.as_bytes())?;
            field(&mut out, 3, h.writer.as_bytes())?;
            if let Some(c) = &h.correlation {
                field(&mut out, 4, c.as_bytes())?;
            }
            if let Some(label) = &h.label {
                field(&mut out, 5, label.as_bytes())?;
            }
            if let Some(tool) = &h.tool {
                field(&mut out, 6, tool.as_bytes())?;
            }
            if h.hint {
                field(&mut out, 7, &[1])?;
            }
            match h.background {
                Background::None => {}
                Background::Firm => field(&mut out, 8, &[1])?,
                Background::Shell => field(&mut out, 8, &[2])?,
            }
        }
        EventKind::Tick
        | EventKind::Placement(_)
        | EventKind::Named { .. }
        | EventKind::StatusClaims(_)
        | EventKind::Focus(_)
        | EventKind::Provided(_) => {}
        EventKind::Activity { active } => out.push(u8::from(*active)),
        EventKind::ProcessSuspend { key: k, suspended } => {
            key(&mut out, AgentKey::Process(*k));
            out.push(u8::from(*suspended));
        }
        EventKind::ChildObserved(c) => {
            key(&mut out, c.key);
            out.extend(c.start.to_le_bytes());
            out.extend(c.last_activity.to_le_bytes());
            out.push(u8::from(c.end.is_some()));
            if let Some(end) = c.end {
                out.extend(end.to_le_bytes());
            }
            field(&mut out, 2, c.session.as_bytes())?;
            field(&mut out, 3, c.id.as_bytes())?;
            field(&mut out, 5, c.label.as_bytes())?;
        }
        EventKind::ToolWaitObserved(w) => {
            key(&mut out, w.key);
            out.extend(w.start.to_le_bytes());
            out.push(u8::from(w.end.is_some()));
            if let Some(end) = w.end {
                out.extend(end.to_le_bytes());
            }
            field(&mut out, 2, w.session.as_bytes())?;
            field(&mut out, 3, w.writer.as_bytes())?;
        }
        EventKind::ToolCallObserved(c) => {
            out.extend(c.start.to_le_bytes());
            out.extend(c.end.to_le_bytes());
            field(&mut out, 2, c.session.as_bytes())?;
            field(&mut out, 3, c.writer.as_bytes())?;
            field(&mut out, 8, c.id.as_bytes())?;
            field(&mut out, 9, c.command.as_bytes())?;
            field(&mut out, 10, c.description.as_bytes())?;
            field(&mut out, 11, c.category.as_bytes())?;
        }
        EventKind::WorkflowObserved { key: k, run } => {
            key(&mut out, *k);
            field(&mut out, 1, run.json().to_string().as_bytes())?;
        }
        EventKind::WorkerObserved { child, worker } => {
            let child = encode(&Event {
                at: event.at,
                kind: EventKind::ChildObserved(child.clone()),
            })?;
            field(&mut out, 1, &child)?;
            field(&mut out, 2, worker.json().to_string().as_bytes())?;
        }
        EventKind::BlockSighting(_) => return Err(invalid()),
        EventKind::AttentionAnswered(a) => {
            key(&mut out, a.key);
            out.extend(a.start.to_le_bytes());
            field(&mut out, 2, a.session.as_bytes())?;
            if let Some(correlation) = &a.correlation {
                field(&mut out, 4, correlation.as_bytes())?;
            }
        }
        EventKind::SessionSnapshot(s) => {
            key(&mut out, s.key);
            out.extend(s.since.to_le_bytes());
            out.push(s.status as u8);
            out.push(u8::from(s.user_input));
            field(&mut out, 2, s.session.as_bytes())?;
            if let Some(previous) = &s.previous {
                field(&mut out, 3, previous.as_bytes())?;
            }
        }
        EventKind::Usage(u) => {
            key(&mut out, u.key);
            out.extend(u.at.to_le_bytes());
            for n in u.tokens {
                out.extend(n.to_le_bytes());
            }
            out.push(u8::from(u.cost_micros.is_some()));
            if let Some(cost) = u.cost_micros {
                out.extend(cost.to_le_bytes());
            }
            field(&mut out, 2, u.session.as_bytes())?;
            field(&mut out, 6, u.model.as_bytes())?;
            field(&mut out, 7, u.message.as_bytes())?;
        }
    }
    if out.len() > MAX_RECORD {
        return Err(invalid());
    }
    Ok(out)
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let bytes = self.0.get(..N).ok_or_else(invalid)?.try_into().unwrap();
        self.0 = &self.0[N..];
        Ok(bytes)
    }
    fn byte(&mut self) -> io::Result<u8> {
        Ok(self.take::<1>()?[0])
    }
    fn key(&mut self) -> io::Result<AgentKey> {
        let key = AgentKey::from_bytes(self.take()?);
        let (pid, _, boot) = key.parts();
        if pid <= 0 || boot == 0 {
            return Err(invalid());
        }
        Ok(key)
    }
    fn fields(&mut self) -> io::Result<std::collections::HashMap<u8, &'a [u8]>> {
        let mut out = std::collections::HashMap::new();
        while !self.0.is_empty() {
            let tag = self.byte()?;
            let len = u16::from_le_bytes(self.take()?) as usize;
            let value = self.0.get(..len).ok_or_else(invalid)?;
            self.0 = &self.0[len..];
            if out.insert(tag, value).is_some() {
                return Err(invalid());
            }
        }
        Ok(out)
    }
}

fn text(fields: &std::collections::HashMap<u8, &[u8]>, tag: u8) -> io::Result<Option<String>> {
    fields
        .get(&tag)
        .map(|b| {
            std::str::from_utf8(b)
                .map(str::to_owned)
                .map_err(|_| invalid())
        })
        .transpose()
}

pub fn decode(bytes: &[u8]) -> io::Result<Event> {
    if bytes.len() > MAX_RECORD {
        return Err(invalid());
    }
    let mut r = Reader(bytes);
    if r.byte()? != 1 {
        return Err(invalid());
    }
    let kind = r.byte()?;
    let at = i64::from_le_bytes(r.take()?);
    if at < 0 {
        return Err(invalid());
    }
    let kind = match kind {
        0 => {
            let k = r.key()?;
            let ppid = i32::from_le_bytes(r.take()?);
            let tty = i32::from_le_bytes(r.take()?);
            let harness = r.byte()?;
            let state =
                crate::sys::ProcState::from_char(r.byte()? as char).ok_or_else(invalid)?;
            let fields = r.fields()?;
            let harness = match harness {
                0 => Harness::Claude,
                1 => Harness::Codex,
                2 => Harness::Pi,
                3 => text(&fields, 2)?
                    .and_then(|s| crate::harness::Source::parse(&s))
                    .map(Harness::External)
                    .ok_or_else(invalid)?,
                _ => return Err(invalid()),
            };
            let cwd = fields
                .get(&1)
                .map(|b| PathBuf::from(std::ffi::OsString::from_vec(b.to_vec())));
            match k {
                AgentKey::Process(k) => EventKind::ProcessDetect(Process {
                    pid: k.pid,
                    starttime: k.starttime,
                    boot: k.boot,
                    ppid,
                    tty,
                    harness,
                    state,
                    cwd,
                }),
                AgentKey::Reported { serial } => {
                    let Harness::External(source) = harness else {
                        return Err(invalid());
                    };
                    EventKind::ReportedDetect { source, serial, cwd }
                }
            }
        }
        1 => {
            let k = r.key()?;
            r.fields()?;
            match k {
                AgentKey::Process(k) => EventKind::ProcessDeath(k),
                AgentKey::Reported { serial } => EventKind::ReportedEnd { serial },
            }
        }
        2 => {
            let key = r.key()?;
            let fields = r.fields()?;
            EventKind::SessionStart {
                key,
                session: text(&fields, 2)?
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                    .ok_or_else(invalid)?,
            }
        }
        3 => {
            let key = match r.byte()? {
                0 => None,
                1 => Some(r.key()?),
                _ => return Err(invalid()),
            };
            let action = match r.byte()? {
                0 => Action::SessionStart,
                1 => Action::SessionEnd,
                2 => Action::RunStart,
                3 => Action::RunEnd,
                4 => Action::RunFailed,
                5 => Action::AttentionRaise,
                6 => Action::AttentionClear,
                7 => Action::Rescan,
                8 => Action::ToolStart,
                9 => Action::RunLimited,
                _ => return Err(invalid()),
            };
            let user_input = match r.byte()? {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            };
            let fields = r.fields()?;
            let session = text(&fields, 2)?
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or_else(invalid)?;
            let writer = text(&fields, 3)?.unwrap_or_default();
            let correlation = text(&fields, 4)?;
            let label = text(&fields, 5)?;
            let tool = text(&fields, 6)?;
            let hint = match fields.get(&7) {
                None => false,
                Some([1]) => true,
                Some(_) => return Err(invalid()),
            };
            let background = match fields.get(&8) {
                None => Background::None,
                Some([1]) => Background::Firm,
                Some([2]) => Background::Shell,
                Some(_) => return Err(invalid()),
            };
            if writer.len() > 256
                || correlation.as_ref().is_some_and(|s| s.len() > 256)
                || label.as_ref().is_some_and(|s| s.len() > 256)
                || tool.as_ref().is_some_and(|s| s.len() > 256)
            {
                return Err(invalid());
            }
            EventKind::Hook(Hook {
                key,
                action,
                user_input,
                session,
                writer,
                correlation,
                label,
                tool,
                hint,
                background,
            })
        }
        4 => {
            r.fields()?;
            EventKind::Tick
        }
        13 => {
            let AgentKey::Process(key) = r.key()? else {
                return Err(invalid());
            };
            r.fields()?;
            EventKind::ShellsGone(key)
        }
        12 => {
            let key = r.key()?;
            let since = i64::from_le_bytes(r.take()?);
            let status = crate::model::status::Status::from_u8(r.byte()?);
            let user_input = match r.byte()? {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            };
            let fields = r.fields()?;
            let session = text(&fields, 2)?.ok_or_else(invalid)?;
            let previous = text(&fields, 3)?;
            if since < 0
                || since > at
                || !matches!(status, Status::Working | Status::Idle | Status::Permission)
                || session.is_empty()
                || session.len() > 200
                || previous
                    .as_ref()
                    .is_some_and(|s| s.is_empty() || s.len() > 200)
            {
                return Err(invalid());
            }
            EventKind::SessionSnapshot(crate::model::events::Snapshot {
                key,
                session,
                previous,
                since,
                status,
                user_input,
            })
        }
        10 => {
            let key = r.key()?;
            let fields = r.fields()?;
            let value = serde_json::from_slice(fields.get(&1).ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            let run = crate::workflows::Run::parse(&value).ok_or_else(invalid)?;
            EventKind::WorkflowObserved { key, run }
        }
        11 => {
            let fields = r.fields()?;
            let bytes = fields.get(&1).ok_or_else(invalid)?;
            if bytes.get(1) != Some(&5) {
                return Err(invalid());
            }
            let EventKind::ChildObserved(child) = decode(bytes)?.kind else {
                return Err(invalid());
            };
            let value = serde_json::from_slice(fields.get(&2).ok_or_else(invalid)?)
                .map_err(|_| invalid())?;
            let worker = crate::workflows::Worker::parse(&value).ok_or_else(invalid)?;
            if child.session != worker.session || child.id != worker.id {
                return Err(invalid());
            }
            EventKind::WorkerObserved { child, worker }
        }
        5 => {
            let key = r.key()?;
            let start = i64::from_le_bytes(r.take()?);
            let last_activity = i64::from_le_bytes(r.take()?);
            let end = match r.byte()? {
                0 => None,
                1 => Some(i64::from_le_bytes(r.take()?)),
                _ => return Err(invalid()),
            };
            if start < 0 || last_activity < start || end.is_some_and(|end| end < start) {
                return Err(invalid());
            }
            let fields = r.fields()?;
            let session = text(&fields, 2)?.ok_or_else(invalid)?;
            let id = text(&fields, 3)?.ok_or_else(invalid)?;
            let label = text(&fields, 5)?.unwrap_or_default();
            if session.is_empty()
                || session.len() > 256
                || id.is_empty()
                || id.len() > 256
                || label.len() > 256
            {
                return Err(invalid());
            }
            EventKind::ChildObserved(ChildObservation {
                key,
                session,
                id,
                label,
                start,
                last_activity,
                end,
            })
        }
        14 => {
            let key = r.key()?;
            let start = i64::from_le_bytes(r.take()?);
            let end = match r.byte()? {
                0 => None,
                1 => Some(i64::from_le_bytes(r.take()?)),
                _ => return Err(invalid()),
            };
            if start < 0 || end.is_some_and(|end| end < start) {
                return Err(invalid());
            }
            let fields = r.fields()?;
            let session = text(&fields, 2)?.ok_or_else(invalid)?;
            let writer = text(&fields, 3)?.unwrap_or_default();
            if session.is_empty() || session.len() > 256 || writer.len() > 256 {
                return Err(invalid());
            }
            EventKind::ToolWaitObserved(ToolWait { key, session, writer, start, end })
        }
        15 => {
            let start = i64::from_le_bytes(r.take()?);
            let end = i64::from_le_bytes(r.take()?);
            if start < 0 || end < start {
                return Err(invalid());
            }
            let fields = r.fields()?;
            let session = text(&fields, 2)?.ok_or_else(invalid)?;
            let writer = text(&fields, 3)?.unwrap_or_default();
            let id = text(&fields, 8)?.ok_or_else(invalid)?;
            let command = text(&fields, 9)?.unwrap_or_default();
            let description = text(&fields, 10)?.unwrap_or_default();
            let category = text(&fields, 11)?.unwrap_or_default();
            if session.is_empty()
                || session.len() > 256
                || writer.len() > 256
                || id.is_empty()
                || id.len() > 256
                || command.len() > 2048
                || description.len() > 1024
                || category.len() > 256
            {
                return Err(invalid());
            }
            EventKind::ToolCallObserved(ToolCall { session, writer, id, start, end, command, description, category })
        }
        6 => {
            let key = r.key()?;
            let at = i64::from_le_bytes(r.take()?);
            let mut tokens = [0; 4];
            for n in &mut tokens {
                *n = u64::from_le_bytes(r.take()?);
            }
            let cost_micros = match r.byte()? {
                0 => None,
                1 => Some(u64::from_le_bytes(r.take()?)),
                _ => return Err(invalid()),
            };
            let fields = r.fields()?;
            let session = text(&fields, 2)?.ok_or_else(invalid)?;
            let model = text(&fields, 6)?.ok_or_else(invalid)?;
            let message = text(&fields, 7)?.ok_or_else(invalid)?;
            if session.is_empty()
                || session.len() > 256
                || model.len() > 256
                || message.is_empty()
                || message.len() > 256
            {
                return Err(invalid());
            }
            EventKind::Usage(Usage {
                at,
                key,
                session,
                model,
                message,
                tokens,
                cost_micros,
            })
        }
        7 => {
            let active = match r.byte()? {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            };
            r.fields()?;
            EventKind::Activity { active }
        }
        8 => {
            let AgentKey::Process(key) = r.key()? else {
                return Err(invalid());
            };
            let suspended = match r.byte()? {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            };
            r.fields()?;
            EventKind::ProcessSuspend { key, suspended }
        }
        9 => {
            let key = r.key()?;
            let start = i64::from_le_bytes(r.take()?);
            let fields = r.fields()?;
            let session = text(&fields, 2)?
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or_else(invalid)?;
            let correlation = text(&fields, 4)?;
            if start < 0 || start > at || correlation.as_ref().is_some_and(|s| s.len() > 256) {
                return Err(invalid());
            }
            EventKind::AttentionAnswered(crate::model::events::AttentionAnswered {
                key,
                session,
                start,
                correlation,
            })
        }
        _ => return Err(invalid()),
    };
    Ok(Event { at, kind })
}
