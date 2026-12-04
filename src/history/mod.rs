//! Manages all persistence for Switchboard, when `History` is
//! turned on.
//!
//! `History` is the only handle the ingest loop holds: the one value it calls
//! to journal an event or store a row. When on, each call is sent to the
//! writer thread, which owns the SQLite connection. When off, the call does
//! nothing.

mod edges;
#[cfg(feature = "attention")]
pub mod operator;
#[cfg(feature = "history")]
pub mod query;
#[cfg(feature = "history")]
pub mod rebuild;
#[cfg(feature = "history")]
pub mod sqlite;

use crate::{
    children::Closed,
    config::Record,
    journal,
    model::events::{Event, ToolCall, Usage},
    model::switchboard::Switchboard,
    settled::Settled,
};
pub use edges::{Edge, EdgeLog, Edges};
#[cfg(feature = "history")]
pub use sqlite::*;
use std::path::PathBuf;

#[cfg_attr(feature = "attention", allow(clippy::large_enum_variant))]
pub enum History {
    Off,
    #[cfg(feature = "history")]
    On(Writer),
}

impl History {
    #[cfg(feature = "history")]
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
        #[cfg(feature = "history")]
        match Writer::open(path) {
            Ok((writer, events)) => return (History::On(writer), events),
            Err(error) => eprintln!("switchboard: child history disabled: {error}"),
        }
        #[cfg(not(feature = "history"))]
        let _ = path;
        (History::Off, Vec::new())
    }

    pub fn apply(&mut self, board: &mut Switchboard, event: Event) -> bool {
        match self {
            History::Off => journal::apply(board, event, &mut Vec::new()),
            #[cfg(feature = "history")]
            History::On(writer) => journal::apply(board, event, &mut writer.entries),
        }
    }

    pub fn record(&mut self, settled: Settled, closed: Vec<Closed>) {
        #[cfg(feature = "history")]
        if let History::On(writer) = self
            && !writer.record(settled, closed)
        {
            self.turn_off();
        }
        #[cfg(not(feature = "history"))]
        let _ = (settled, closed);
    }

    pub fn edge(&mut self, at: i64, edge: Edge) {
        #[cfg(feature = "history")]
        if let History::On(writer) = self
            && !writer.edge(at, edge)
        {
            self.turn_off();
        }
        #[cfg(not(feature = "history"))]
        let _ = (at, edge);
    }

    #[cfg(feature = "attention")]
    pub fn operator(&mut self, rows: Vec<crate::model::operator::OperatorRow>) {
        if rows.is_empty() {
            return;
        }
        if let History::On(writer) = self
            && !writer.operator(rows)
        {
            self.turn_off();
        }
    }

    #[cfg(feature = "attention")]
    pub fn operator_recent(&self) -> Vec<crate::model::operator::OperatorRow> {
        match self {
            History::On(writer) => writer.recent_operator(),
            History::Off => Vec::new(),
        }
    }

    #[cfg(feature = "attention")]
    pub fn readers_recent(&self) -> Vec<(i64, Edge)> {
        match self {
            History::On(writer) => writer.recent_readers(),
            History::Off => Vec::new(),
        }
    }

    pub fn usage(&mut self, at: i64, usage: Usage) {
        #[cfg(feature = "history")]
        if let History::On(writer) = self
            && writer.sender.send(Message::Usage { at, usage }).is_err()
        {
            self.turn_off();
        }
        #[cfg(not(feature = "history"))]
        let _ = (at, usage);
    }

    pub fn tool_call(&mut self, call: ToolCall) {
        #[cfg(feature = "history")]
        if let History::On(writer) = self
            && writer.sender.send(Message::ToolCall(call)).is_err()
        {
            self.turn_off();
        }
        #[cfg(not(feature = "history"))]
        let _ = call;
    }

    pub fn edges_around(&self, start: i64, end: i64) -> Edges {
        #[cfg(feature = "history")]
        if let History::On(writer) = self {
            return writer.log.around(start, end);
        }
        let _ = (start, end);
        Edges::default()
    }

    pub fn is_on(&self) -> bool {
        #[cfg(feature = "history")]
        return matches!(self, History::On(_));
        #[cfg(not(feature = "history"))]
        false
    }

    pub fn close(self) {
        #[cfg(feature = "history")]
        if let History::On(writer) = self {
            writer.close();
        }
    }

    #[cfg(feature = "history")]
    fn turn_off(&mut self) {
        eprintln!("switchboard: child history writer stopped; recording is off");
        *self = History::Off;
    }
}
