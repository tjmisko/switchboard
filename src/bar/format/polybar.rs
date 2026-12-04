//! Polybar status line.

use crate::present::Cell;
use crate::model::status::Status;

pub fn line(cells: &[Cell]) -> String {
    cells
        .iter()
        .map(|cell| {
            let colour = if cell.dim {
                Status::Unknown.colour()
            } else {
                cell.status.colour()
            };
            let label: String = cell
                .label
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .take(24)
                .collect();
            let label = label.replace('%', "%%");
            let mut text = format!("%{{F{colour}}}\u{25cf}%{{F-}} {label}");
            if cell.focused {
                text = format!("%{{u#fab387}}%{{+u}}{text}%{{-u}}");
            }
            let command = format!("switchboard focus {}", cell.selector).replace(':', "\\:");
            format!("%{{A1:{command}:}}{text}%{{A}}")
        })
        .collect::<Vec<_>>()
        .join("  ")
}
