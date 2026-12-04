//! The JSON board for bars with no adapter of their own.

use crate::model::status::Tone;
use crate::present::Cell;
use serde_json::{Value, json};

pub fn cell(cell: &Cell) -> Value {
    json!({"selector": cell.selector, "label": cell.label, "status": cell.status.name(),
        "tone": cell.status.tone().class(), "focused": cell.focused, "dim": cell.dim, "tooltip": cell.tooltip})
}

pub fn board(cells: &[Cell], up: bool, mode: &str) -> String {
    let attention = cells
        .iter()
        .filter(|cell| !cell.suspended && cell.status.tone() == Tone::Attention)
        .count();
    json!({"up": up, "count": cells.len(), "attention": attention, "mode": mode,
        "sessions": cells.iter().map(cell).collect::<Vec<_>>()})
    .to_string()
}
