// A session's hover card as lines of colored spans; Waybar's tooltip and the
// native bar's card both draw from it.

use crate::bar::format::waybar::{also_suspended, escape};
use crate::bar::palette;
use crate::model::status::Status;
use crate::present::Cell;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ink {
    Plain,
    // A `#rrggbb` color from the palette.
    Color(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub ink: Ink,
    pub caps: bool,
}

// What a line of the card says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Header,
    Status,
    Title,
    Facts,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub part: Part,
    pub spans: Vec<Span>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    pub lines: Vec<Line>,
}

// What to do with a field the session lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Missing {
    // Show it as Waybar always has: empty, or pid null.
    Show,
    Drop,
}

fn span(text: impl Into<String>, ink: Ink) -> Span {
    Span {
        text: text.into(),
        ink,
        caps: false,
    }
}

impl Card {
    pub fn of(cell: &Cell, missing: Missing) -> Card {
        let colour = palette::colour(cell.status);
        let muted = Ink::Color(palette::colour(Status::Unknown));
        let status = cell.status.name();
        let state = if also_suspended(cell) {
            format!("{status} · suspended")
        } else {
            format!("{status} · {}m", cell.age)
        };
        let show = missing == Missing::Show;
        let mut title = Vec::new();
        if show || !cell.full.is_empty() {
            title.push(Span {
                caps: true,
                ..span(cell.full.to_lowercase(), Ink::Plain)
            });
        }
        if show || !cell.cwd.is_empty() {
            title.push(span("  ", Ink::Plain));
            title.push(span(cell.cwd.clone(), muted));
        }
        let children = match cell.children {
            1 => "1 child".to_owned(),
            n => format!("{n} children"),
        };
        let pid = match (cell.pid, show) {
            (Some(pid), _) => Some(pid.to_string()),
            (None, true) => Some("null".to_owned()),
            (None, false) => None,
        };
        let facts = match pid {
            Some(pid) => format!("up {}m · pid {pid} · {children}", cell.up),
            None => format!("up {}m · {children}", cell.up),
        };
        let lines = [
            (Part::Header, title),
            (
                Part::Status,
                vec![span(format!("● {state}"), Ink::Color(colour))],
            ),
            (Part::Title, vec![span(cell.task.clone(), Ink::Plain)]),
            (Part::Facts, vec![span(facts, muted)]),
        ];
        Card {
            lines: lines
                .into_iter()
                .filter(|(_, spans)| show || spans.iter().any(|span| !span.text.trim().is_empty()))
                .map(|(part, spans)| Line { part, spans })
                .collect(),
        }
    }

    // Pango markup, one line of text per line.
    pub fn markup(&self) -> String {
        self.lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| {
                        let text = escape(&span.text);
                        let text = match span.ink {
                            Ink::Plain => text,
                            Ink::Color(color) => {
                                format!("<span foreground='{color}'>{text}</span>")
                            }
                        };
                        match span.caps {
                            true => format!("<span variant='small-caps'>{text}</span>"),
                            false => text,
                        }
                    })
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell() -> Cell {
        Cell {
            selector: "sel".into(),
            label: "switchboard Fix <it>".into(),
            project: "switchboard".into(),
            full: "SwitchBoard".into(),
            task: "Fix <it> & ship".into(),
            status: Status::Working,
            suspended: false,
            stale: false,
            dim: false,
            focused: true,
            remote: false,
            navigable: true,
            pid: Some(1_549_084),
            cwd: "/home/user/Projects/switchboard".into(),
            age: 3,
            up: 42,
            children: 1,
            workspace: None,
            tooltip: String::new(),
        }
    }

    fn text(card: &Card) -> Vec<String> {
        card.lines
            .iter()
            .map(|line| line.spans.iter().map(|span| span.text.as_str()).collect())
            .collect()
    }

    #[test]
    fn should_give_the_waybar_markup_when_rendering_the_card_as_markup() {
        assert_eq!(
            Card::of(&cell(), Missing::Show).markup(),
            "<span variant='small-caps'>switchboard</span>  <span foreground='#9399b2'>/home/user/Projects/switchboard</span>\n\
             <span foreground='#a6e3a1'>● working · 3m</span>\n\
             Fix &lt;it&gt; &amp; ship\n\
             <span foreground='#9399b2'>up 42m · pid 1549084 · 1 child</span>"
        );
    }

    #[test]
    fn should_keep_empty_fields_and_a_null_pid_when_missing_ones_are_shown() {
        let bare = Cell {
            pid: None,
            cwd: String::new(),
            task: String::new(),
            children: 2,
            ..cell()
        };
        let card = Card::of(&bare, Missing::Show);
        assert_eq!(
            text(&card),
            [
                "switchboard  ",
                "● working · 3m",
                "",
                "up 42m · pid null · 2 children"
            ]
        );
    }

    #[test]
    fn should_drop_the_parts_of_missing_fields_when_they_are_dropped() {
        let bare = Cell {
            pid: None,
            cwd: String::new(),
            task: String::new(),
            ..cell()
        };
        let dropped = Card::of(&bare, Missing::Drop);
        assert_eq!(
            text(&dropped),
            ["switchboard", "● working · 3m", "up 42m · 1 child"]
        );
        let parts: Vec<Part> = dropped.lines.iter().map(|line| line.part).collect();
        assert_eq!(parts, [Part::Header, Part::Status, Part::Facts]);
        assert_eq!(
            text(&Card::of(&cell(), Missing::Drop)),
            text(&Card::of(&cell(), Missing::Show))
        );
    }

    #[test]
    fn should_say_suspended_instead_of_the_age_when_a_session_is_also_suspended() {
        let paused = Cell {
            suspended: true,
            ..cell()
        };
        assert_eq!(
            text(&Card::of(&paused, Missing::Drop))[1],
            "● working · suspended"
        );
        let caps = &Card::of(&cell(), Missing::Drop).lines[0].spans[0];
        assert!(caps.caps && caps.ink == Ink::Plain);
    }
}
