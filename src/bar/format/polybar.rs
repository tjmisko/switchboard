//! Polybar status line.

use crate::bar::palette;
use crate::model::status::Status;
use crate::present::Cell;

pub fn cell(cell: &Cell) -> String {
    let colour = palette::colour(if cell.dim {
        Status::Unknown
    } else {
        cell.status
    });
    let label: String = cell
        .label
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(24)
        .collect();
    let label = label.replace('%', "%%");
    let mut text = format!("%{{F{colour}}}\u{25cf}%{{F-}} {label}");
    if cell.focused {
        text = format!("%{{u{}}}%{{+u}}{text}%{{-u}}", palette::FOCUS);
    }
    let command = format!("switchboard focus {}", cell.selector).replace(':', "\\:");
    format!("%{{A1:{command}:}}{text}%{{A}}")
}

pub fn line(cells: &[Cell]) -> String {
    cells.iter().map(cell).collect::<Vec<_>>().join("  ")
}
