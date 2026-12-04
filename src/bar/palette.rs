//! Status colors for the bars and the board.

use crate::model::status::{Status, Tone};

pub const FOCUS: &str = "#fab387";

pub fn colour(status: Status) -> &'static str {
    match status.tone() {
        Tone::Working => "#a6e3a1",
        Tone::Idle => "#f9e2af",
        Tone::Attention => "#f38ba8",
        Tone::Muted => "#9399b2",
    }
}

/// Fill and border colors. Working and idle follow the switchboard.nexus chip:
/// the status hue (#3fb950, #d29922) as the border, 42% of it over #0d1117 as
/// the fill, and 60% of it over white when focused. The rest are from
/// `waybar/circles/style.css`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub fill: [u8; 3],
    pub border: [u8; 3],
}

pub fn style(status: Status, focused: bool) -> Style {
    let (fill, border, focus) = match status.tone() {
        Tone::Working => ([0x22, 0x58, 0x2f], [0x3f, 0xb9, 0x50], [0x8c, 0xd5, 0x96]),
        Tone::Idle => ([0x60, 0x4a, 0x1c], [0xd2, 0x99, 0x22], [0xe4, 0xc2, 0x7a]),
        Tone::Attention => ([0x5a, 0x1e, 0x1e], [0x8a, 0x3a, 0x3a], [0xec, 0x80, 0x80]),
        Tone::Muted => ([0x24, 0x24, 0x28], [0x3f, 0x3f, 0x4a], [0x8b, 0x8b, 0xa8]),
    };
    Style {
        fill,
        border: if focused { focus } else { border },
    }
}
