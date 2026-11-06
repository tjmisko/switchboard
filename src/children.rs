#[derive(Debug, Clone, PartialEq)]
pub struct Closed {
    pub session: String,
    pub id: String,
    pub label: String,
    pub start: i64,
    pub end: i64,
    pub suspect: bool,
}

pub const SUSPECT_AFTER_MS: i64 = 3 * 60 * 60 * 1000;

// Workflow containers legitimately run for hours.
pub fn overlong(id: &str, start: i64, end: i64) -> bool {
    !id.starts_with("wf_") && end - start > SUSPECT_AFTER_MS
}
