use crate::model::status::Status;

pub const FOCUS: &str = "#fab387";

// Both tables are in tone order: working, idle, attention, muted.
const COLOURS: [&str; 4] = ["#a6e3a1", "#f9e2af", "#f38ba8", "#9399b2"];

pub fn colour(status: Status) -> &'static str {
    COLOURS[status.tone() as usize]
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

const STYLES: [[[u8; 3]; 3]; 4] = [
    [[0x22, 0x58, 0x2f], [0x3f, 0xb9, 0x50], [0x8c, 0xd5, 0x96]],
    [[0x60, 0x4a, 0x1c], [0xd2, 0x99, 0x22], [0xe4, 0xc2, 0x7a]],
    [[0x5a, 0x1e, 0x1e], [0x8a, 0x3a, 0x3a], [0xec, 0x80, 0x80]],
    [[0x24, 0x24, 0x28], [0x3f, 0x3f, 0x4a], [0x8b, 0x8b, 0xa8]],
];

pub fn style(status: Status, focused: bool) -> Style {
    let [fill, border, focus] = STYLES[status.tone() as usize];
    Style {
        fill,
        border: if focused { focus } else { border },
    }
}
