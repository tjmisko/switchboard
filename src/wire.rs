use crate::{events::{Action, Event, EventKind, Hook}, harness::Harness, process::{Process, ProcessKey}};
use std::{io, os::unix::ffi::{OsStrExt, OsStringExt}, path::PathBuf};

pub const MAX_RECORD: usize = 65536;

fn invalid() -> io::Error { io::Error::new(io::ErrorKind::InvalidData, "invalid switchboard record") }

fn key(out: &mut Vec<u8>, key: ProcessKey) {
    out.extend(key.pid.to_le_bytes());
    out.extend(key.starttime.to_le_bytes());
    out.extend(key.boot.to_le_bytes());
}

fn field(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) -> io::Result<()> {
    let len = u16::try_from(bytes.len()).map_err(|_| invalid())?;
    out.push(tag);
    out.extend(len.to_le_bytes());
    out.extend(bytes);
    Ok(())
}

pub fn encode(event: &Event) -> io::Result<Vec<u8>> {
    let kind = match event.kind { EventKind::ProcessDetect(_) => 0, EventKind::ProcessDeath(_) => 1,
        EventKind::SessionStart { .. } => 2, EventKind::Hook(_) => 3, EventKind::Tick => 4 };
    let mut out = vec![1, kind];
    out.extend(event.at.to_le_bytes());
    match &event.kind {
        EventKind::ProcessDetect(p) => {
            key(&mut out, p.process_key());
            out.extend(p.ppid.to_le_bytes());
            out.extend(p.tty.to_le_bytes());
            out.push(match p.harness { Harness::Claude => 0, Harness::Codex => 1, Harness::Pi => 2 });
            use procfs::process::ProcState::*;
            out.push(match p.state { Running => b'R', Sleeping => b'S', Waiting => b'D', Zombie => b'Z',
                Stopped => b'T', Tracing => b't', Dead => b'X', Wakekill => b'K', Waking => b'W', Parked => b'P', Idle => b'I' });
            if let Some(cwd) = &p.cwd { field(&mut out, 1, cwd.as_os_str().as_bytes())?; }
        }
        EventKind::ProcessDeath(k) => key(&mut out, *k),
        EventKind::SessionStart { key: k, session } => { key(&mut out, *k); field(&mut out, 2, session.as_bytes())?; }
        EventKind::Hook(h) => {
            out.push(u8::from(h.key.is_some()));
            if let Some(k) = h.key { key(&mut out, k); }
            out.push(match h.action { Action::SessionStart => 0, Action::SessionEnd => 1, Action::RunStart => 2,
                Action::RunEnd => 3, Action::RunFailed => 4, Action::AttentionRaise => 5, Action::AttentionClear => 6 });
            out.push(u8::from(h.user_input));
            field(&mut out, 2, h.session.as_bytes())?;
            field(&mut out, 3, h.writer.as_bytes())?;
            if let Some(c) = &h.correlation { field(&mut out, 4, c.as_bytes())?; }
            if let Some(label) = &h.label { field(&mut out, 5, label.as_bytes())?; }
        }
        EventKind::Tick => {}
    }
    if out.len() > MAX_RECORD { return Err(invalid()); }
    Ok(out)
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let bytes = self.0.get(..N).ok_or_else(invalid)?.try_into().unwrap();
        self.0 = &self.0[N..];
        Ok(bytes)
    }
    fn byte(&mut self) -> io::Result<u8> { Ok(self.take::<1>()?[0]) }
    fn key(&mut self) -> io::Result<ProcessKey> {
        let key = ProcessKey { pid: i32::from_le_bytes(self.take()?), starttime: u64::from_le_bytes(self.take()?), boot: u128::from_le_bytes(self.take()?) };
        if key.pid <= 0 || key.boot == 0 { return Err(invalid()); }
        Ok(key)
    }
    fn fields(&mut self) -> io::Result<std::collections::HashMap<u8, &'a [u8]>> {
        let mut out = std::collections::HashMap::new();
        while !self.0.is_empty() {
            let tag = self.byte()?;
            let len = u16::from_le_bytes(self.take()?) as usize;
            let value = self.0.get(..len).ok_or_else(invalid)?;
            self.0 = &self.0[len..];
            if out.insert(tag, value).is_some() { return Err(invalid()); }
        }
        Ok(out)
    }
}

fn text(fields: &std::collections::HashMap<u8, &[u8]>, tag: u8) -> io::Result<Option<String>> {
    fields.get(&tag).map(|b| std::str::from_utf8(b).map(str::to_owned).map_err(|_| invalid())).transpose()
}

pub fn decode(bytes: &[u8]) -> io::Result<Event> {
    if bytes.len() > MAX_RECORD { return Err(invalid()); }
    let mut r = Reader(bytes);
    if r.byte()? != 1 { return Err(invalid()); }
    let kind = r.byte()?;
    let at = i64::from_le_bytes(r.take()?);
    if at < 0 { return Err(invalid()); }
    let kind = match kind {
        0 => {
            let k = r.key()?;
            let ppid = i32::from_le_bytes(r.take()?);
            let tty = i32::from_le_bytes(r.take()?);
            let harness = match r.byte()? { 0 => Harness::Claude, 1 => Harness::Codex, 2 => Harness::Pi, _ => return Err(invalid()) };
            let state = procfs::process::ProcState::from_char(r.byte()? as char).ok_or_else(invalid)?;
            let fields = r.fields()?;
            let cwd = fields.get(&1).map(|b| PathBuf::from(std::ffi::OsString::from_vec(b.to_vec())));
            EventKind::ProcessDetect(Process { pid: k.pid, starttime: k.starttime, boot: k.boot, ppid, tty, harness, state, cwd })
        }
        1 => { let k = r.key()?; r.fields()?; EventKind::ProcessDeath(k) }
        2 => {
            let key = r.key()?;
            let fields = r.fields()?;
            EventKind::SessionStart { key, session: text(&fields, 2)?.filter(|s| !s.is_empty() && s.len() <= 256).ok_or_else(invalid)? }
        }
        3 => {
            let key = match r.byte()? { 0 => None, 1 => Some(r.key()?), _ => return Err(invalid()) };
            let action = match r.byte()? { 0 => Action::SessionStart, 1 => Action::SessionEnd, 2 => Action::RunStart,
                3 => Action::RunEnd, 4 => Action::RunFailed, 5 => Action::AttentionRaise, 6 => Action::AttentionClear, _ => return Err(invalid()) };
            let user_input = match r.byte()? { 0 => false, 1 => true, _ => return Err(invalid()) };
            let fields = r.fields()?;
            let session = text(&fields, 2)?.filter(|s| !s.is_empty() && s.len() <= 256).ok_or_else(invalid)?;
            let writer = text(&fields, 3)?.unwrap_or_default();
            let correlation = text(&fields, 4)?;
            let label = text(&fields, 5)?;
            if writer.len() > 256 || correlation.as_ref().is_some_and(|s| s.len() > 256) || label.as_ref().is_some_and(|s| s.len() > 256) { return Err(invalid()); }
            EventKind::Hook(Hook { key, action, user_input, session, writer, correlation, label })
        }
        4 => { r.fields()?; EventKind::Tick }
        _ => return Err(invalid()),
    };
    Ok(Event { at, kind })
}
