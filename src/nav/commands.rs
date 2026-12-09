//! Parses commands accepted by the command socket (`commands.sock`).

use super::{PaneState, parse_pane_state};
use crate::federation::{self, PaneId};

#[derive(Debug, PartialEq)]
pub enum Verb {
    Next,
    Prev,
    Cycle,
    Attention,
    Focus(String),
}

impl Verb {
    pub fn text(&self) -> String {
        match self {
            Verb::Next => "next".into(),
            Verb::Prev => "prev".into(),
            Verb::Cycle => "cycle".into(),
            Verb::Attention => "attention".into(),
            Verb::Focus(selector) => format!("focus {selector}"),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Command {
    Metrics,
    Health,
    List,
    Mode { attention_only: bool },
    PaneState(PaneState),
    PaneBind { value: String, pane: PaneId },
    Navigate(Verb),
}

pub const UNKNOWN: &str = "target unavailable or unknown command";

pub fn parse(text: &str) -> Result<Command, &'static str> {
    match text {
        "metrics" => return Ok(Command::Metrics),
        "health" => return Ok(Command::Health),
        "list" => return Ok(Command::List),
        "mode all" => {
            return Ok(Command::Mode {
                attention_only: false,
            });
        }
        "mode attention" => {
            return Ok(Command::Mode {
                attention_only: true,
            });
        }
        "next" => return Ok(Command::Navigate(Verb::Next)),
        "prev" => return Ok(Command::Navigate(Verb::Prev)),
        "cycle" => return Ok(Command::Navigate(Verb::Cycle)),
        "attention" => return Ok(Command::Navigate(Verb::Attention)),
        _ => {}
    }
    if text.starts_with("pane-state ") {
        let state = parse_pane_state(text)
            .ok_or("usage: pane-state GUI WINDOW PANE true|false [SEEN_MS]")?;
        return Ok(Command::PaneState(state));
    }
    if text.starts_with("pane-bind ") {
        let (value, pane) =
            federation::parse_pane_bind(text).ok_or("usage: pane-bind VALUE GUI WINDOW PANE")?;
        return Ok(Command::PaneBind { value, pane });
    }
    match text.strip_prefix("focus ") {
        Some(selector) => Ok(Command::Navigate(Verb::Focus(selector.into()))),
        None => Err(UNKNOWN),
    }
}
