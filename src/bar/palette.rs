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

/// Fill and border colors; working and idle match the dashboard chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    pub fill: [u8; 3],
    pub border: [u8; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shades {
    pub fill: [u8; 3],
    pub border: [u8; 3],
    pub focus: [u8; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub working: Shades,
    pub idle: Shades,
    pub attention: Shades,
    pub muted: Shades,
    pub text: [u8; 3],
    pub background: [u8; 3],
}

impl Palette {
    pub const DEFAULT: Palette = Palette {
        working: Shades {
            fill: [0x22, 0x58, 0x2f],
            border: [0x3f, 0xb9, 0x50],
            focus: [0x8c, 0xd5, 0x96],
        },
        idle: Shades {
            fill: [0x60, 0x4a, 0x1c],
            border: [0xd2, 0x99, 0x22],
            focus: [0xe4, 0xc2, 0x7a],
        },
        attention: Shades {
            fill: [0x5a, 0x1e, 0x1e],
            border: [0x8a, 0x3a, 0x3a],
            focus: [0xec, 0x80, 0x80],
        },
        muted: Shades {
            fill: [0x24, 0x24, 0x28],
            border: [0x3f, 0x3f, 0x4a],
            focus: [0x8b, 0x8b, 0xa8],
        },
        text: [0xdc, 0xde, 0xea],
        background: [0x1a, 0x1b, 0x26],
    };

    pub fn shades(&self, status: Status) -> Shades {
        match status.tone() {
            Tone::Working => self.working,
            Tone::Idle => self.idle,
            Tone::Attention => self.attention,
            Tone::Muted => self.muted,
        }
    }

    pub fn style(&self, status: Status, focused: bool) -> Style {
        let shades = match status.tone() {
            Tone::Working => self.working,
            Tone::Idle => self.idle,
            Tone::Attention => self.attention,
            Tone::Muted => self.muted,
        };
        Style {
            fill: shades.fill,
            border: if focused { shades.focus } else { shades.border },
        }
    }

    // A tone takes fill, border and focus; text and background take one color.
    pub fn set(&mut self, role: &str, colors: &[&str]) -> Result<(), String> {
        let parsed = colors
            .iter()
            .map(|text| hex(text).ok_or_else(|| format!("{text} is not an rrggbb color")))
            .collect::<Result<Vec<_>, _>>()?;
        let shades = match role {
            "working" => &mut self.working,
            "idle" => &mut self.idle,
            "attention" => &mut self.attention,
            "muted" => &mut self.muted,
            "text" | "background" => {
                let [color] = parsed[..] else {
                    return Err(format!("{role} takes one color"));
                };
                match role {
                    "text" => self.text = color,
                    _ => self.background = color,
                }
                return Ok(());
            }
            _ => {
                return Err(format!(
                    "unknown role {role}; use working, idle, attention, muted, text or background"
                ));
            }
        };
        let [fill, border, focus] = parsed[..] else {
            return Err(format!("{role} takes three colors: fill, border and focus"));
        };
        *shades = Shades {
            fill,
            border,
            focus,
        };
        Ok(())
    }
}

impl Default for Palette {
    fn default() -> Palette {
        Palette::DEFAULT
    }
}

pub fn hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
    Some([channel(0)?, channel(2)?, channel(4)?])
}

pub fn style(status: Status, focused: bool) -> Style {
    Palette::DEFAULT.style(status, focused)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_replace_a_tone_when_given_fill_border_and_focus() {
        let mut palette = Palette::DEFAULT;
        palette
            .set("working", &["#010203", "#0A0B0c", "#ffffff"])
            .unwrap();
        assert_eq!(
            palette.style(Status::Working, false),
            Style {
                fill: [1, 2, 3],
                border: [10, 11, 12]
            }
        );
        assert_eq!(palette.style(Status::Working, true).border, [255; 3]);
        assert_eq!(
            palette.style(Status::Idle, false),
            style(Status::Idle, false)
        );
    }

    #[test]
    fn should_set_text_and_background_when_given_one_color() {
        let mut palette = Palette::DEFAULT;
        palette.set("text", &["#102030"]).unwrap();
        // a config line cannot hold `#`, which starts a comment there
        palette.set("background", &["000000"]).unwrap();
        assert_eq!(palette.text, [0x10, 0x20, 0x30]);
        assert_eq!(palette.background, [0; 3]);
    }

    #[test]
    fn should_refuse_when_the_role_or_a_color_is_wrong() {
        let mut palette = Palette::DEFAULT;
        for (role, colors) in [
            ("glow", vec!["#000000"]),
            ("text", vec![]),
            ("text", vec!["#000000", "#000000"]),
            ("idle", vec!["#000000", "#000000"]),
            ("idle", vec!["#000000", "#000000", "#000000", "#000000"]),
            ("text", vec!["#00000"]),
            ("text", vec!["#0000000"]),
            ("text", vec!["#00000g"]),
            ("text", vec!["#+12345"]),
            ("text", vec!["#ééé"]),
        ] {
            assert!(palette.set(role, &colors).is_err(), "{role} {colors:?}");
        }
        assert_eq!(palette, Palette::DEFAULT);
    }
}
