//! Plain text for bars that show a line as it is.

use crate::present::Cell;

pub fn cell(cell: &Cell) -> String {
    let label = cell.label.replace(|c: char| c.is_control(), " ");
    format!("{label} ({})", cell.status.name())
}

pub fn line(cells: &[Cell]) -> String {
    cells.iter().map(cell).collect::<Vec<_>>().join("  ")
}
