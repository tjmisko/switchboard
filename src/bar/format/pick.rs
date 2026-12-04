//! Prints agent session lines for custom pickers over agent sessions (`switchboard pick`)

use crate::present::Cell;

pub fn lines(cells: &[Cell]) -> String {
    let clean = |text: &str| text.replace(|c: char| c.is_control(), " ");
    cells
        .iter()
        .map(|cell| {
            let workspace = cell.workspace.map(|n| n.to_string()).unwrap_or_default();
            format!(
                "{}\t{}\t{}\t{}\n",
                cell.selector,
                clean(&cell.label),
                workspace,
                clean(&cell.cwd)
            )
        })
        .collect()
}
