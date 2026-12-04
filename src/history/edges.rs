//! Log of status, activity, focus, window, input and reader edges.

use crate::model::events::Focus;
use std::collections::VecDeque;

const ACTIVITY_EDGES: usize = 100_000;
const FOCUS_EDGES: usize = 100_000;

#[derive(Debug, Clone, PartialEq)]
pub enum Edge {
    Activity(bool),
    Focus(Focus),
    #[cfg(feature = "attention")]
    Window(crate::model::events::WindowContext),
    #[cfg(feature = "attention")]
    Input(bool),
    #[cfg(feature = "attention")]
    ReaderAttach {
        pid: i32,
        starttime: u64,
        window: u32,
        resource: String,
        title: String,
        agent: Option<String>,
        session: Option<String>,
    },
    #[cfg(feature = "attention")]
    ReaderDetach {
        pid: i32,
    },
}

#[derive(Debug, Default, Clone, PartialEq)]
pub struct Edges {
    pub activity: Vec<(i64, bool)>,
    pub focus: Vec<(i64, Focus)>,
}

#[derive(Default)]
pub struct EdgeLog {
    activity: VecDeque<(i64, bool)>,
    activity_new: Vec<(i64, bool)>,
    focus: VecDeque<(i64, Focus)>,
    focus_new: Vec<(i64, Focus)>,
    focus_seen: i64,
}

impl EdgeLog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, at: i64, edge: Edge) -> bool {
        match edge {
            Edge::Activity(active) => self.push_activity(at, active),
            Edge::Focus(target) => self.push_focus(at, target),
            #[cfg(feature = "attention")]
            _ => false,
        }
    }

    fn push_activity(&mut self, at: i64, active: bool) -> bool {
        if self
            .activity
            .back()
            .is_some_and(|(last_at, state)| *state == active || at < *last_at)
        {
            return false;
        }
        if self.activity.len() >= ACTIVITY_EDGES {
            self.activity.pop_front();
        }
        self.activity.push_back((at, active));
        self.activity_new.push((at, active));
        true
    }

    fn push_focus(&mut self, at: i64, target: Focus) -> bool {
        if self
            .focus
            .back()
            .is_some_and(|(_, last)| *last == target || at < self.focus_seen)
        {
            return false;
        }
        if self.focus.len() >= FOCUS_EDGES {
            self.focus.pop_front();
        }
        let stamped = self.focus.back().map_or(at, |(last, _)| at.max(last + 1));
        self.focus_seen = at;
        self.focus.push_back((stamped, target.clone()));
        self.focus_new.push((stamped, target));
        true
    }

    pub fn activity(&self) -> &VecDeque<(i64, bool)> {
        &self.activity
    }

    pub fn focus(&self) -> &VecDeque<(i64, Focus)> {
        &self.focus
    }

    pub fn around(&self, start: i64, end: i64) -> Edges {
        Edges {
            activity: around(&self.activity, start, end),
            focus: around(&self.focus, start, end),
        }
    }

    pub fn trim_flushed(&mut self, activity_at: i64, focus_at: i64) {
        while self.activity.len() > 1 && self.activity.front().is_some_and(|e| e.0 < activity_at) {
            self.activity.pop_front();
        }
        while self.focus.len() > 1 && self.focus.front().is_some_and(|e| e.0 <= focus_at) {
            self.focus.pop_front();
        }
    }

    pub fn take_new(&mut self) -> Edges {
        Edges {
            activity: std::mem::take(&mut self.activity_new),
            focus: std::mem::take(&mut self.focus_new),
        }
    }
}

fn around<T: Clone>(edges: &VecDeque<(i64, T)>, start: i64, end: i64) -> Vec<(i64, T)> {
    let before = edges.partition_point(|e| e.0 < start);
    let inside = edges.partition_point(|e| e.0 < end);
    edges
        .range(before.saturating_sub(1)..(inside + 1).min(edges.len()))
        .cloned()
        .collect()
}
