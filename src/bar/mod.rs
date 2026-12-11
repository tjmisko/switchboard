//! Status-bar output: the formats a bar module prints.

pub mod card;
pub mod follow;
pub mod palette;

pub mod format {
    pub mod json;
    pub mod pick;
    pub mod polybar;
    pub mod summary;
    pub mod text;
    pub mod waybar;
}

use crate::present::{self, Cell, Feed, Projects};
use format::{json, polybar, summary, text, waybar};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Format {
    Json,
    #[default]
    Waybar,
    Polybar,
    Text,
}

impl Format {
    pub fn parse(name: &str) -> Option<Format> {
        match name {
            "json" => Some(Format::Json),
            "waybar" => Some(Format::Waybar),
            "polybar" => Some(Format::Polybar),
            "text" => Some(Format::Text),
            _ => None,
        }
    }
}

// What one bar module shows: the whole board, or the cell in one slot.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Bar {
    pub format: Format,
    pub slot: Option<usize>,
}

impl Bar {
    pub fn show(self, feed: &Feed, up: bool) -> String {
        let empty = Feed::default();
        let feed = if up { feed } else { &empty };
        let cells = present::cells(
            feed,
            &Projects::load(),
            chrono::Utc::now().timestamp_millis(),
        );
        self.draw(feed, &cells, up, &present::mode().unwrap_or_default())
    }

    pub fn draw(self, feed: &Feed, cells: &[Cell], up: bool, mode: &str) -> String {
        let Some(index) = self.slot else {
            return match self.format {
                Format::Json => json::board(cells, up, mode),
                Format::Waybar => {
                    let mut line: serde_json::Value =
                        serde_json::from_str(&summary::bar(feed)).unwrap_or_default();
                    line["up"] = up.into();
                    line.to_string()
                }
                Format::Polybar => polybar::line(cells),
                Format::Text => text::line(cells),
            };
        };
        let cell = cells.get(index);
        match self.format {
            Format::Json => {
                cell.map_or_else(|| "{}".to_owned(), |cell| json::cell(cell).to_string())
            }
            Format::Waybar => waybar::slots(cells, waybar::slot_width())
                .into_iter()
                .nth(index)
                .unwrap_or_default(),
            Format::Polybar => cell.map(polybar::cell).unwrap_or_default(),
            Format::Text => cell.map(text::cell).unwrap_or_default(),
        }
    }
}
