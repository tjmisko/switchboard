//! Waybar slots, chips and circles.

use crate::bar::palette;
use crate::present::{Cell, fit};
use crate::{process::ProcessKey, model::status::Status};
use serde_json::json;

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn key_string(text: &str) -> String {
    text.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
        .replace(' ', "\\s")
}

pub fn slot_width() -> f64 {
    std::env::var("SWITCHBOARD_WAYBAR_WIDTH")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|n| n.is_finite() && *n > 0.)
        .unwrap_or(1400.)
}

fn also_suspended(cell: &Cell) -> bool {
    cell.suspended && cell.status != Status::Suspended
}

fn classes(cell: &Cell) -> Vec<&'static str> {
    let tone = cell.status.tone().class();
    let mut classes = vec![tone];
    if cell.status.name() != tone {
        classes.push(cell.status.name());
    }
    if cell.focused {
        classes.push("focused");
    }
    if cell.stale {
        classes.push("stale");
    }
    if also_suspended(cell) {
        classes.push("suspended");
    }
    if cell.remote {
        classes.push("remote");
    }
    classes
}

fn markup(cell: &Cell) -> String {
    let colour = palette::colour(cell.status);
    let muted = palette::colour(Status::Unknown);
    let status = cell.status.name();
    let state = if also_suspended(cell) {
        format!("{status} · suspended")
    } else {
        format!("{status} · {}m", cell.age)
    };
    format!(
        "<span variant='small-caps'>{}</span>  <span foreground='{muted}'>{}</span>\n<span foreground='{colour}'>● {state}</span>\n{}\n<span foreground='{muted}'>up {}m · pid {} · {}</span>",
        escape(&cell.full.to_lowercase()),
        escape(&cell.cwd),
        escape(&cell.task),
        cell.up,
        cell.pid.map_or("null".to_owned(), |pid| pid.to_string()),
        match cell.children {
            1 => "1 child".to_owned(),
            n => format!("{n} children"),
        }
    )
}

pub fn slots(cells: &[Cell], width: f64) -> Vec<String> {
    let shown = &cells[..cells.len().min(10)];
    let labels: Vec<String> = shown.iter().map(|cell| cell.label.clone()).collect();
    let mut slots: Vec<String> = shown
        .iter()
        .zip(fit(&labels, width))
        .map(|(cell, label)| {
            let classes = classes(cell);
            let split = cell.project.chars().count();
            let prefix: String = label.chars().take(split).collect();
            let tail: String = label.chars().skip(split).collect();
            json!({"text": format!("<span size='90%'><b>{}</b>{}</span>", escape(&prefix), escape(&tail)),
                "tooltip": markup(cell), "class": classes, "alt": classes[0], "selector": cell.selector})
            .to_string()
        })
        .collect();
    slots.resize(10, json!({"text":"", "class":["empty"]}).to_string());
    slots
}

pub fn frame(
    cells: &[Cell],
    mode: &str,
    connected: bool,
    visible: bool,
    owner: ProcessKey,
) -> String {
    let sessions: Vec<_> = cells
        .iter()
        .enumerate()
        .map(|(index, cell)| {
            json!({"key": cell.selector, "index": index, "pid": cell.pid, "label": cell.label, "status": cell.status.name(),
                "classes": classes(cell), "suspended": cell.suspended, "focused": cell.focused, "navigable": cell.navigable,
                "focus_selector": cell.selector, "tooltip": cell.tooltip, "tooltip_markup": markup(cell)})
        })
        .collect();
    json!({"version":1, "mode":mode, "connected":connected, "visible":visible, "publisher_pid":owner.pid, "publisher_started":owner.starttime, "sessions":sessions})
        .to_string()
}

pub fn circles(
    cells: &[Cell],
    mode: &str,
    connected: bool,
    visible: bool,
    owner: ProcessKey,
) -> String {
    let mut ini = format!(
        "[display]\nversion=1\nmode={mode}\nconnected={connected}\nvisible={visible}\npublisher_pid={}\npublisher_started={}\ncount={}\n",
        owner.pid,
        owner.starttime,
        cells.len()
    );
    for (index, cell) in cells.iter().enumerate() {
        ini.push_str(&format!(
            "\n[session-{index}]\nkey={}\nselector={}\ntooltip={}\ntooltip_markup={}\nclasses={}\n",
            key_string(&cell.selector),
            key_string(&cell.selector),
            key_string(&cell.tooltip),
            key_string(&markup(cell)),
            classes(cell)
                .iter()
                .map(|class| format!("{};", key_string(class).replace(';', "\\;")))
                .collect::<String>()
        ));
    }
    ini
}
