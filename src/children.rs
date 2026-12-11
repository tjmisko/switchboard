//! Closed child agent's span.

#[derive(Debug, Clone, PartialEq)]
pub struct Closed {
    pub session: String,
    pub id: String,
    pub label: String,
    pub start: i64,
    pub end: i64,
    pub suspect: bool,
    pub kind: crate::model::events::ChildKind,
}
