use crate::events::{Action, Hook};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct Span {
    pub start: i64,
    pub end: Option<i64>,
    pub writer: String,
    pub correlation: Option<String>,
    pub user_input: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Spans {
    pub activity: Vec<Span>,
    pub attention: Vec<Span>,
    edges: HashMap<(String, bool), i64>,
    pub idle: bool,
}

impl Spans {
    pub fn status(&self) -> u8 {
        if self.attention.iter().any(|s| s.end.is_none()) { 3 }
        else if self.activity.iter().any(|s| s.end.is_none()) { 1 }
        else if self.idle { 2 }
        else { 0 }
    }

    pub fn close(&mut self, at: i64) {
        for span in self.activity.iter_mut().chain(self.attention.iter_mut()) {
            if span.end.is_none() { span.end = Some(at.max(span.start)); }
        }
    }

    pub fn apply(&mut self, hook: &Hook, at: i64) -> bool {
        let attention = matches!(hook.action, Action::AttentionRaise | Action::AttentionClear);
        let key = (hook.writer.clone(), attention);
        if self.edges.get(&key).is_some_and(|last| at <= *last) { return false; }
        let before = (self.activity.clone(), self.attention.clone(), self.idle);
        let spans = if attention { &mut self.attention } else { &mut self.activity };
        match hook.action {
            Action::RunStart | Action::AttentionRaise => {
                if !spans.iter().any(|s| s.end.is_none() && s.writer == hook.writer && s.correlation == hook.correlation) {
                    spans.push(Span { start: at, end: None, writer: hook.writer.clone(), correlation: hook.correlation.clone(), user_input: hook.user_input });
                }
            }
            Action::RunEnd | Action::RunFailed => {
                for span in spans.iter_mut().filter(|s| s.writer == hook.writer && s.end.is_none()) {
                    if hook.correlation.is_none() || span.correlation == hook.correlation { span.end = Some(at.max(span.start)); }
                }
                for span in self.attention.iter_mut().filter(|s| s.writer == hook.writer && s.end.is_none()) {
                    if span.start <= at && (hook.correlation.is_none() || span.correlation == hook.correlation) { span.end = Some(at); }
                }
                self.idle = true;
            }
            Action::AttentionClear => {
                for span in spans.iter_mut().filter(|s| s.writer == hook.writer && s.end.is_none()) {
                    if hook.correlation.is_some() && span.correlation == hook.correlation { span.end = Some(at.max(span.start)); }
                }
            }
            _ => return false,
        }
        self.edges.insert(key, at);
        before != (self.activity.clone(), self.attention.clone(), self.idle)
    }
}
