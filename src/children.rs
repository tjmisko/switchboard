//! A child agent's span once it has closed.

#[derive(Debug, Clone, PartialEq)]
pub struct Closed {
    pub session: String,
    pub id: String,
    pub label: String,
    pub start: i64,
    pub end: i64,
    pub suspect: bool,
}

