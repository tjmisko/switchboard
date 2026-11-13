mod edges;
pub mod sqlite;

use crate::{
    children::Closed,
    config::Record,
    events::{Event, Usage},
    journal,
    settled::Settled,
    switchboard::Switchboard,
};
pub use edges::{Edge, EdgeLog, Edges};
pub use sqlite::*;
use std::path::PathBuf;

pub enum History {
    Off,
    On(Writer),
}

impl History {
    pub fn detached(sender: std::sync::mpsc::Sender<Message>) -> History {
        History::On(Writer::detached(sender))
    }

    pub fn open(record: &Record) -> (History, Vec<Event>) {
        Self::open_at(record, crate::config::history_path())
    }

    pub fn open_at(record: &Record, path: PathBuf) -> (History, Vec<Event>) {
        if matches!(record, Record::Nothing) {
            return (History::Off, Vec::new());
        }
        match Writer::open(path) {
            Ok((writer, events)) => (History::On(writer), events),
            Err(error) => {
                eprintln!("switchboard: child history disabled: {error}");
                (History::Off, Vec::new())
            }
        }
    }

    pub fn apply(&mut self, board: &mut Switchboard, event: Event) -> bool {
        match self {
            History::Off => journal::apply(board, event, &mut Vec::new()),
            History::On(writer) => journal::apply(board, event, &mut writer.entries),
        }
    }

    pub fn record(&mut self, settled: Settled, closed: Vec<Closed>) {
        let History::On(writer) = self else {
            return;
        };
        writer.trim();
        let entries = std::mem::take(&mut writer.entries);
        let mut sent = true;
        if !entries.is_empty() {
            sent &= writer.sender.send(Message::Journal(entries)).is_ok();
        }
        if !closed.is_empty() {
            sent &= writer.sender.send(Message::Closed(closed)).is_ok();
        }
        if !settled.is_empty() {
            sent &= writer.sender.send(Message::Settled(settled)).is_ok();
        }
        if !sent {
            self.turn_off();
        }
    }

    pub fn edge(&mut self, at: i64, edge: Edge) {
        let History::On(writer) = self else {
            return;
        };
        if !writer.log.push(at, edge) {
            return;
        }
        let new = writer.log.take_new();
        let settled = Settled {
            activity: new.activity,
            focus: new.focus,
            ..Settled::default()
        };
        if writer.sender.send(Message::Settled(settled)).is_err() {
            self.turn_off();
        }
    }

    pub fn usage(&mut self, at: i64, usage: Usage) {
        let History::On(writer) = self else {
            return;
        };
        if writer.sender.send(Message::Usage { at, usage }).is_err() {
            self.turn_off();
        }
    }

    pub fn import_logs(&mut self, dir: PathBuf) {
        let History::On(writer) = self else {
            return;
        };
        if writer.sender.send(Message::Import(dir)).is_err() {
            self.turn_off();
        }
    }

    pub fn edges_around(&self, start: i64, end: i64) -> Edges {
        match self {
            History::Off => Edges::default(),
            History::On(writer) => writer.log.around(start, end),
        }
    }

    pub fn is_on(&self) -> bool {
        matches!(self, History::On(_))
    }

    pub fn close(self) {
        if let History::On(writer) = self {
            writer.close();
        }
    }

    fn turn_off(&mut self) {
        eprintln!("switchboard: child history writer stopped; recording is off");
        *self = History::Off;
    }
}
