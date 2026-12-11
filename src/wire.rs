//! Binary encoding of events used over sockets and in the journal.

use crate::model::status::Status;
use crate::{
    harness::Harness,
    model::agents::AgentKey,
    model::events::{
        Action, ChildKind, ChildObservation, Descendant, Event, EventKind, Hook, TaskDeclared,
        ToolCall, ToolWait, TreeDiff, Usage,
    },
    model::tasks::{EndReason, ProcessOrigin, Role, TaskId, TaskKind},
    process::{Process, ProcessKey},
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
    io::Error::new(io::ErrorKind::InvalidData, "invalid Switchboard record")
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
pub const TREE_CHUNK: usize = 64;
pub const SNAPSHOT_CAP: usize = 64;

fn optional_key(out: &mut Vec<u8>, k: Option<AgentKey>) {
    out.push(u8::from(k.is_some()));
    if let Some(k) = k {
        key(out, k);
    }
}

fn task_id(id: &TaskId) -> Vec<u8> {
    match id {
        TaskId::Harness(id) => [&[0], id.as_bytes()].concat(),
        TaskId::Process(k) => [&[1][..], &AgentKey::Process(*k).to_bytes()].concat(),
    }
}

fn declared(out: &mut Vec<u8>, d: &TaskDeclared) -> io::Result<()> {
    out.push(match d.kind {
        TaskKind::Agent => 0,
        TaskKind::Process => 1,
        TaskKind::Timer => 2,
        TaskKind::External => 3,
    });
    out.push(match d.role {
        None => 0,
        Some(Role::Service) => 1,
        Some(Role::Work) => 2,
    });
    out.extend(d.start.to_le_bytes());
    field(out, 3, &task_id(&d.id))?;
    if let Some(command) = &d.command {
        field(out, 9, command.as_bytes())?;
    }
    Ok(())
}

fn descendant(out: &mut Vec<u8>, d: &Descendant) {
    key(out, AgentKey::Process(d.key));
    out.extend(d.ppid.to_le_bytes());
    out.extend(d.start.to_le_bytes());
    out.push(match d.origin {
        ProcessOrigin::Runner => 0,
        ProcessOrigin::Tool => 1,
        ProcessOrigin::Direct => 2,
        ProcessOrigin::Unknown => 3,
    });
    out.push(u8::from(d.listening));
    out.push(u8::from(d.command.is_some()));
    if let Some(command) = &d.command {
        out.extend(command.as_bytes());
    }
}

fn compact_keys(out: &mut Vec<u8>, tag: u8, keys: &[ProcessKey]) -> io::Result<()> {
    let joined: Vec<u8> = keys
        .iter()
        .flat_map(|k| AgentKey::Process(*k).to_bytes()[..12].to_vec())
        .collect();
    field(out, tag, &joined)
}

fn compact_descendant(out: &mut Vec<u8>, d: &Descendant, previous: Option<&str>) {
    out.extend(d.key.pid.to_le_bytes());
    out.extend(d.key.starttime.to_le_bytes());
    out.extend(d.ppid.to_le_bytes());
    out.extend(d.start.to_le_bytes());
    out.push(match d.origin {
        ProcessOrigin::Runner => 0,
        ProcessOrigin::Tool => 1,
        ProcessOrigin::Direct => 2,
        ProcessOrigin::Unknown => 3,
    });
    out.push(u8::from(d.listening));
    match d.command.as_deref() {
        None => out.push(0),
        Some(command) if Some(command) == previous => out.push(2),
        Some(command) => {
            out.push(1);
            out.extend(command.as_bytes());
        }
    }
}

fn nested(out: &mut Vec<u8>, tag: u8, entries: &[Vec<u8>]) -> io::Result<()> {
    let mut joined = Vec::new();
    for entry in entries {
        let len = u16::try_from(entry.len()).map_err(|_| invalid())?;
        joined.extend(len.to_le_bytes());
        joined.extend(entry);
    }
    field(out, tag, &joined)
}

fn keys(out: &mut Vec<u8>, tag: u8, keys: &[ProcessKey]) -> io::Result<()> {
    let joined: Vec<u8> = keys
        .iter()
        .flat_map(|k| AgentKey::Process(*k).to_bytes())
        .collect();
    field(out, tag, &joined)
}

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
        EventKind::ToolWaitObserved(_) => 14,
        EventKind::ToolCallObserved(_) => 15,
        EventKind::TaskStarted(_) => 16,
        EventKind::TaskEnded { .. } => 17,
        EventKind::TaskSnapshot { .. } => 18,
        EventKind::ProcessTreeObserved(_) => 19,
        #[cfg(feature = "attention")]
        EventKind::Window(_) => 20,
        #[cfg(feature = "attention")]
        EventKind::Input { .. } => 21,
        #[cfg(feature = "attention")]
        EventKind::ReaderAttach { .. } => 24,
        #[cfg(feature = "attention")]
        EventKind::ReaderDetach { .. } => 23,
        EventKind::BlockSighting(_) => return Err(invalid()),
        EventKind::Placement(_)
        | EventKind::Named { .. }
        | EventKind::StatusClaims(_)
        | EventKind::Focus(_)
        | EventKind::SourceTasks { .. }
        | EventKind::Provided(_) => {
            return Err(invalid());
        }
    };
    let mut out = vec![1, kind];
    out.extend(event.at.to_le_bytes());
    match &event.kind {
        EventKind::ReportedDetect {
            source,
            serial,
            cwd,
        } => {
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
                Harness::Opencode => 4,
            });
            out.push(p.state.to_char() as u8);
            if let Some(cwd) = &p.cwd {
                field(&mut out, 1, cwd.as_os_str().as_bytes())?;
            }
            if let Harness::External(source) = &p.harness {
                field(&mut out, 2, source.as_str().as_bytes())?;
            }
            if let Some(parent) = p.parent {
                field(&mut out, 3, &AgentKey::Process(parent).to_bytes())?;
            }
        }
        EventKind::ProcessDeath(k) => key(&mut out, AgentKey::Process(*k)),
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
            if let Some(model) = &h.model {
                field(&mut out, 9, model.as_bytes())?;
            }
            if let Some(provider) = &h.provider {
                field(&mut out, 10, provider.as_bytes())?;
            }
            if let Some(agent_type) = &h.agent_type {
                field(&mut out, 11, agent_type.as_bytes())?;
            }
        }
        EventKind::Tick
        | EventKind::Placement(_)
        | EventKind::Named { .. }
        | EventKind::StatusClaims(_)
        | EventKind::Focus(_)
        | EventKind::SourceTasks { .. }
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
            if c.blocking {
                field(&mut out, 6, &[])?;
            }
            if c.in_flight {
                field(&mut out, 7, &[])?;
            }
            if c.kind == ChildKind::Workflow {
                field(&mut out, 8, &[])?;
            }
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
        EventKind::TaskStarted(d) => {
            optional_key(&mut out, d.key);
            declared(&mut out, d)?;
            field(&mut out, 2, d.session.as_bytes())?;
        }
        EventKind::TaskEnded {
            key: k,
            session,
            id,
            reason,
        } => {
            optional_key(&mut out, *k);
            out.push(match reason {
                EndReason::Exited => 0,
                EndReason::Withdrawn => 1,
                EndReason::Expired => 2,
                EndReason::OwnerGone => 3,
            });
            field(&mut out, 2, session.as_bytes())?;
            field(&mut out, 3, &task_id(id))?;
        }
        EventKind::TaskSnapshot {
            key: k,
            session,
            tasks,
        } => {
            if tasks.len() > SNAPSHOT_CAP {
                return Err(invalid());
            }
            optional_key(&mut out, *k);
            field(&mut out, 2, session.as_bytes())?;
            let mut entries = Vec::with_capacity(tasks.len());
            for task in tasks {
                let mut entry = Vec::new();
                declared(&mut entry, task)?;
                entries.push(entry);
            }
            nested(&mut out, 10, &entries)?;
        }
        EventKind::ProcessTreeObserved(diff) => {
            if diff.started.len() > TREE_CHUNK
                || diff.ended.len() > TREE_CHUNK
                || diff.listening.len() > TREE_CHUNK
            {
                return Err(invalid());
            }
            key(&mut out, AgentKey::Process(diff.harness));
            let boot = diff.harness.boot;
            let compact = diff
                .started
                .iter()
                .map(|d| d.key)
                .chain(diff.ended.iter().copied())
                .chain(diff.listening.iter().copied())
                .all(|k| k.boot == boot);
            out.push(u8::from(diff.full) | (u8::from(diff.more) << 1) | (u8::from(compact) << 2));
            let mut previous: Option<&str> = None;
            let entries: Vec<Vec<u8>> = diff
                .started
                .iter()
                .map(|d| {
                    let mut entry = Vec::new();
                    if compact {
                        compact_descendant(&mut entry, d, previous);
                        previous = d.command.as_deref().or(previous);
                    } else {
                        descendant(&mut entry, d);
                    }
                    entry
                })
                .collect();
            nested(&mut out, 1, &entries)?;
            if compact {
                compact_keys(&mut out, 2, &diff.ended)?;
                compact_keys(&mut out, 3, &diff.listening)?;
            } else {
                keys(&mut out, 2, &diff.ended)?;
                keys(&mut out, 3, &diff.listening)?;
            }
        }
        #[cfg(feature = "attention")]
        EventKind::Window(w) => {
            out.extend(w.pid.to_le_bytes());
            field(&mut out, 1, w.app.as_bytes())?;
            if let Some(project) = &w.project {
                field(&mut out, 2, project.as_os_str().as_bytes())?;
            }
        }
        #[cfg(feature = "attention")]
        EventKind::Input { active } => out.push(u8::from(*active)),
        #[cfg(feature = "attention")]
        EventKind::ReaderAttach {
            pid,
            starttime,
            window,
            resource,
            title,
            agent,
            session,
        } => {
            out.extend(pid.to_le_bytes());
            out.extend(starttime.to_le_bytes());
            out.extend(window.to_le_bytes());
            if let Some(agent) = agent {
                field(&mut out, 1, agent.as_bytes())?;
            }
            if let Some(session) = session {
                field(&mut out, 2, session.as_bytes())?;
            }
            if !resource.is_empty() {
                field(&mut out, 3, resource.as_bytes())?;
            }
            if !title.is_empty() {
                field(&mut out, 4, title.as_bytes())?;
            }
        }
        #[cfg(feature = "attention")]
        EventKind::ReaderDetach { pid } => out.extend(pid.to_le_bytes()),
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
            if let Some(provider) = &u.provider {
                field(&mut out, 8, provider.as_bytes())?;
            }
            if let Some(child) = &u.child {
                field(&mut out, 3, child.as_bytes())?;
            }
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
    fn optional_key(&mut self) -> io::Result<Option<AgentKey>> {
        match self.byte()? {
            0 => Ok(None),
            1 => Ok(Some(self.key()?)),
            _ => Err(invalid()),
        }
    }
    fn process_key(&mut self) -> io::Result<ProcessKey> {
        match self.key()? {
            AgentKey::Process(k) => Ok(k),
            AgentKey::Reported { .. } => Err(invalid()),
        }
    }
    fn flag(&mut self) -> io::Result<bool> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid()),
        }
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

fn session(fields: &std::collections::HashMap<u8, &[u8]>) -> io::Result<String> {
    text(fields, 2)?
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(invalid)
}

fn decode_task_id(bytes: &[u8]) -> io::Result<TaskId> {
    match bytes.split_first() {
        Some((0, id)) => {
            let id = std::str::from_utf8(id).map_err(|_| invalid())?;
            if id.is_empty() || id.len() > 256 {
                return Err(invalid());
            }
            Ok(TaskId::Harness(id.to_owned()))
        }
        Some((1, rest)) => {
            let mut r = Reader(rest);
            let k = r.process_key()?;
            if !r.0.is_empty() {
                return Err(invalid());
            }
            Ok(TaskId::Process(k))
        }
        _ => Err(invalid()),
    }
}

fn decode_declared(
    r: &mut Reader,
    key: Option<AgentKey>,
) -> io::Result<(TaskDeclared, Option<String>)> {
    let kind = match r.byte()? {
        0 => TaskKind::Agent,
        1 => TaskKind::Process,
        2 => TaskKind::Timer,
        3 => TaskKind::External,
        _ => return Err(invalid()),
    };
    let role = match r.byte()? {
        0 => None,
        1 => Some(Role::Service),
        2 => Some(Role::Work),
        _ => return Err(invalid()),
    };
    let start = i64::from_le_bytes(r.take()?);
    let fields = r.fields()?;
    let id = decode_task_id(fields.get(&3).ok_or_else(invalid)?)?;
    let command = text(&fields, 9)?;
    if start < 0 || command.as_ref().is_some_and(|c| c.len() > 2048) {
        return Err(invalid());
    }
    let session = text(&fields, 2)?;
    let declared = TaskDeclared {
        key,
        session: String::new(),
        id,
        kind,
        command,
        role,
        start,
    };
    Ok((declared, session))
}

fn entries(bytes: &[u8]) -> io::Result<Vec<&[u8]>> {
    let mut r = Reader(bytes);
    let mut out = Vec::new();
    while !r.0.is_empty() {
        let len = u16::from_le_bytes(r.take()?) as usize;
        let entry = r.0.get(..len).ok_or_else(invalid)?;
        r.0 = &r.0[len..];
        out.push(entry);
    }
    Ok(out)
}

fn decode_keys(bytes: &[u8]) -> io::Result<Vec<ProcessKey>> {
    if !bytes.len().is_multiple_of(28) || bytes.len() / 28 > TREE_CHUNK {
        return Err(invalid());
    }
    let mut r = Reader(bytes);
    let mut out = Vec::new();
    while !r.0.is_empty() {
        out.push(r.process_key()?);
    }
    Ok(out)
}

fn decode_compact_keys(bytes: &[u8], boot: u128) -> io::Result<Vec<ProcessKey>> {
    if !bytes.len().is_multiple_of(12) || bytes.len() / 12 > TREE_CHUNK {
        return Err(invalid());
    }
    let mut out = Vec::new();
    for chunk in bytes.as_chunks::<12>().0 {
        let pid = i32::from_le_bytes(chunk[..4].try_into().unwrap());
        if pid <= 0 {
            return Err(invalid());
        }
        out.push(ProcessKey {
            pid,
            starttime: u64::from_le_bytes(chunk[4..].try_into().unwrap()),
            boot,
        });
    }
    Ok(out)
}

fn decode_compact_descendant(
    bytes: &[u8],
    boot: u128,
    previous: Option<&str>,
) -> io::Result<Descendant> {
    let mut r = Reader(bytes);
    let pid = i32::from_le_bytes(r.take()?);
    let starttime = u64::from_le_bytes(r.take()?);
    let ppid = i32::from_le_bytes(r.take()?);
    let start = i64::from_le_bytes(r.take()?);
    let origin = match r.byte()? {
        0 => ProcessOrigin::Runner,
        1 => ProcessOrigin::Tool,
        2 => ProcessOrigin::Direct,
        3 => ProcessOrigin::Unknown,
        _ => return Err(invalid()),
    };
    let listening = r.flag()?;
    let command = match r.byte()? {
        0 if r.0.is_empty() => None,
        1 => {
            let command = std::str::from_utf8(r.0).map_err(|_| invalid())?;
            if command.len() > 2048 {
                return Err(invalid());
            }
            Some(command.to_owned())
        }
        2 if r.0.is_empty() => Some(previous.ok_or_else(invalid)?.to_owned()),
        _ => return Err(invalid()),
    };
    if pid <= 0 || start < 0 {
        return Err(invalid());
    }
    Ok(Descendant {
        key: ProcessKey {
            pid,
            starttime,
            boot,
        },
        ppid,
        start,
        command,
        origin,
        listening,
    })
}

fn decode_descendant(bytes: &[u8]) -> io::Result<Descendant> {
    let mut r = Reader(bytes);
    let key = r.process_key()?;
    let ppid = i32::from_le_bytes(r.take()?);
    let start = i64::from_le_bytes(r.take()?);
    let origin = match r.byte()? {
        0 => ProcessOrigin::Runner,
        1 => ProcessOrigin::Tool,
        2 => ProcessOrigin::Direct,
        3 => ProcessOrigin::Unknown,
        _ => return Err(invalid()),
    };
    let listening = r.flag()?;
    let command = if r.flag()? {
        let command = std::str::from_utf8(r.0).map_err(|_| invalid())?;
        if command.len() > 2048 {
            return Err(invalid());
        }
        Some(command.to_owned())
    } else if r.0.is_empty() {
        None
    } else {
        return Err(invalid());
    };
    if start < 0 {
        return Err(invalid());
    }
    Ok(Descendant {
        key,
        ppid,
        start,
        command,
        origin,
        listening,
    })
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
            let state = crate::sys::ProcState::from_char(r.byte()? as char).ok_or_else(invalid)?;
            let fields = r.fields()?;
            let harness = match harness {
                0 => Harness::Claude,
                1 => Harness::Codex,
                2 => Harness::Pi,
                3 => text(&fields, 2)?
                    .and_then(|s| crate::harness::Source::parse(&s))
                    .map(Harness::External)
                    .ok_or_else(invalid)?,
                4 => Harness::Opencode,
                _ => return Err(invalid()),
            };
            let cwd = fields
                .get(&1)
                .map(|b| PathBuf::from(std::ffi::OsString::from_vec(b.to_vec())));
            let parent = match fields.get(&3) {
                None => None,
                Some(bytes) => {
                    match AgentKey::from_bytes((*bytes).try_into().map_err(|_| invalid())?) {
                        AgentKey::Process(parent) => Some(parent),
                        AgentKey::Reported { .. } => return Err(invalid()),
                    }
                }
            };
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
                    parent,
                }),
                AgentKey::Reported { serial } => {
                    let Harness::External(source) = harness else {
                        return Err(invalid());
                    };
                    EventKind::ReportedDetect {
                        source,
                        serial,
                        cwd,
                    }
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
            let model = text(&fields, 9)?;
            let provider = text(&fields, 10)?;
            let agent_type = text(&fields, 11)?;
            if writer.len() > 256
                || model.as_ref().is_some_and(|s| s.len() > 256)
                || provider.as_ref().is_some_and(|s| s.len() > 256)
                || agent_type.as_ref().is_some_and(|s| s.len() > 256)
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
                model,
                provider,
                agent_type,
            })
        }
        4 => {
            r.fields()?;
            EventKind::Tick
        }
        13 => {
            // Kind 13 was ShellsGone; an old record replays as a tick.
            let AgentKey::Process(_) = r.key()? else {
                return Err(invalid());
            };
            r.fields()?;
            EventKind::Tick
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
            let run = crate::model::workflows::Run::parse(&value).ok_or_else(invalid)?;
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
            let worker = crate::model::workflows::Worker::parse(&value).ok_or_else(invalid)?;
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
                blocking: fields.contains_key(&6),
                in_flight: fields.contains_key(&7),
                kind: if fields.contains_key(&8) {
                    ChildKind::Workflow
                } else {
                    ChildKind::Plain
                },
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
            EventKind::ToolWaitObserved(ToolWait {
                key,
                session,
                writer,
                start,
                end,
            })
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
            EventKind::ToolCallObserved(ToolCall {
                session,
                writer,
                id,
                start,
                end,
                command,
                description,
                category,
            })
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
            let provider = text(&fields, 8)?;
            if provider.as_ref().is_some_and(|s| s.len() > 256) {
                return Err(invalid());
            }
            let child = text(&fields, 3)?;
            if child
                .as_ref()
                .is_some_and(|s| s.is_empty() || s.len() > 256)
            {
                return Err(invalid());
            }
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
                provider,
                message,
                child,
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
        16 => {
            let key = r.optional_key()?;
            let (mut declared, session) = decode_declared(&mut r, key)?;
            declared.session = session
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or_else(invalid)?;
            EventKind::TaskStarted(declared)
        }
        17 => {
            let key = r.optional_key()?;
            let reason = match r.byte()? {
                0 => EndReason::Exited,
                1 => EndReason::Withdrawn,
                2 => EndReason::Expired,
                3 => EndReason::OwnerGone,
                _ => return Err(invalid()),
            };
            let fields = r.fields()?;
            let session = session(&fields)?;
            let id = decode_task_id(fields.get(&3).ok_or_else(invalid)?)?;
            EventKind::TaskEnded {
                key,
                session,
                id,
                reason,
            }
        }
        18 => {
            let key = r.optional_key()?;
            let fields = r.fields()?;
            let session = session(&fields)?;
            let listed = entries(fields.get(&10).ok_or_else(invalid)?)?;
            if listed.len() > SNAPSHOT_CAP {
                return Err(invalid());
            }
            let mut tasks = Vec::with_capacity(listed.len());
            for entry in listed {
                let (mut declared, inner) = decode_declared(&mut Reader(entry), key)?;
                if inner.is_some() {
                    return Err(invalid());
                }
                declared.session.clone_from(&session);
                tasks.push(declared);
            }
            EventKind::TaskSnapshot {
                key,
                session,
                tasks,
            }
        }
        19 => {
            let harness = r.process_key()?;
            let bits = r.byte()?;
            if bits > 7 {
                return Err(invalid());
            }
            let (full, more, compact) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
            let fields = r.fields()?;
            let listed = entries(fields.get(&1).ok_or_else(invalid)?)?;
            if listed.len() > TREE_CHUNK {
                return Err(invalid());
            }
            let (started, ended, listening);
            if compact {
                let mut previous: Option<String> = None;
                let mut rows = Vec::with_capacity(listed.len());
                for entry in listed {
                    let row = decode_compact_descendant(entry, harness.boot, previous.as_deref())?;
                    previous = row.command.clone().or(previous);
                    rows.push(row);
                }
                started = rows;
                ended = decode_compact_keys(fields.get(&2).ok_or_else(invalid)?, harness.boot)?;
                listening = decode_compact_keys(fields.get(&3).ok_or_else(invalid)?, harness.boot)?;
            } else {
                started = listed
                    .into_iter()
                    .map(decode_descendant)
                    .collect::<io::Result<Vec<_>>>()?;
                ended = decode_keys(fields.get(&2).ok_or_else(invalid)?)?;
                listening = decode_keys(fields.get(&3).ok_or_else(invalid)?)?;
            }
            EventKind::ProcessTreeObserved(TreeDiff {
                harness,
                full,
                more,
                started,
                ended,
                listening,
            })
        }
        #[cfg(feature = "attention")]
        20 => {
            let pid = i32::from_le_bytes(r.take()?);
            let fields = r.fields()?;
            let app = text(&fields, 1)?
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .ok_or_else(invalid)?;
            let project = fields
                .get(&2)
                .map(|b| PathBuf::from(std::ffi::OsString::from_vec(b.to_vec())));
            if pid < 0 || project.as_ref().is_some_and(|p| p.as_os_str().is_empty()) {
                return Err(invalid());
            }
            EventKind::Window(crate::model::events::WindowContext { app, pid, project })
        }
        #[cfg(feature = "attention")]
        21 => {
            let active = match r.byte()? {
                0 => false,
                1 => true,
                _ => return Err(invalid()),
            };
            r.fields()?;
            EventKind::Input { active }
        }
        #[cfg(feature = "attention")]
        kind @ (22 | 24) => {
            let pid = i32::from_le_bytes(r.take()?);
            let starttime = u64::from_le_bytes(r.take()?);
            let window = if kind == 24 {
                u32::from_le_bytes(r.take()?)
            } else {
                0
            };
            let fields = r.fields()?;
            let (agent, session) = (text(&fields, 1)?, text(&fields, 2)?);
            let resource = text(&fields, 3)?.unwrap_or_default();
            let title = text(&fields, 4)?.unwrap_or_default();
            let bad =
                |v: &Option<String>| v.as_ref().is_some_and(|s| s.is_empty() || s.len() > 256);
            if pid <= 0
                || bad(&agent)
                || bad(&session)
                || resource.len() > 4096
                || title.len() > 1024
            {
                return Err(invalid());
            }
            EventKind::ReaderAttach {
                pid,
                starttime,
                window,
                resource,
                title,
                agent,
                session,
            }
        }
        #[cfg(feature = "attention")]
        23 => {
            let pid = i32::from_le_bytes(r.take()?);
            r.fields()?;
            if pid <= 0 {
                return Err(invalid());
            }
            EventKind::ReaderDetach { pid }
        }
        _ => return Err(invalid()),
    };
    Ok(Event { at, kind })
}
