//! Joins panes to windows.

use crate::{
    model::location::Location,
    terminal::{Pane, PaneHandle},
    wm::Window,
};
use std::collections::HashMap;

/// `Route` maps Terminal Panes to Window Manager windows.
#[derive(Clone, Debug)]
pub struct Route {
    pub chain: Vec<Pane>,
    pub window: Window,
}

impl Route {
    pub fn pane(&self) -> &Pane {
        self.chain.last().expect("a route has at least one pane")
    }

    pub fn focused(&self) -> bool {
        self.window.focused && self.chain.iter().all(|p| p.focused)
    }

    pub fn place(&self) -> Option<crate::model::events::Place> {
        if self.window.workspace == 0 {
            return None;
        }
        let pane = self.pane();
        Some(crate::model::events::Place {
            workspace: self.window.workspace,
            x: self.window.at.0,
            y: self.window.at.1,
            tab: pane.tab,
            col: pane.col,
            row: pane.row,
        })
    }

    pub fn wezterm_ids(&self) -> Option<(Option<i64>, u64, u64)> {
        self.chain.iter().find_map(|pane| match &pane.handle {
            PaneHandle::WezTerm {
                gui, window, pane, ..
            } => Some((*gui, *window, *pane)),
            _ => None,
        })
    }
}

/// `Marker` is the `[sbw:GUI:WINDOW]` tag at the end of a WezTerm window title.
/// It names the GUI process and the mux window, so a pane can be matched to
/// its window. `*` leaves a part unset.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Marker {
    pub gui: Option<i64>,
    pub window: Option<u64>,
}

impl Marker {
    pub fn parse(text: &str) -> Option<Marker> {
        let (gui, window) = text
            .strip_prefix("[sbw:")?
            .strip_suffix(']')?
            .split_once(':')?;
        Some(Marker {
            gui: Self::number(gui)?,
            window: Self::number(window)?,
        })
    }

    fn number<T: std::str::FromStr>(text: &str) -> Option<Option<T>> {
        if text == "*" {
            return Some(None);
        }
        if text.is_empty() || !text.bytes().all(|c| c.is_ascii_digit()) {
            return None;
        }
        text.parse().ok().map(Some)
    }

    /// The trailing `[sbw:GUI:WINDOW]` of a window title, if it has one.
    pub fn trailing(title: &str) -> Option<Marker> {
        let title = title.trim_end();
        let marker = Marker::parse(&title[title.rfind("[sbw:")?..])?;
        (marker.gui.is_some() && marker.window.is_some()).then_some(marker)
    }

    pub fn fits(self, carried: Marker, window_pid: i32) -> bool {
        let gui = self.gui.unwrap_or(i64::from(window_pid));
        let (Some(window), Some(carried_window)) = (self.window, carried.window) else {
            return false;
        };
        carried.gui == Some(gui) && window == carried_window
    }

    fn stands_for_app(self, window_pid: i32) -> bool {
        self.gui == Some(i64::from(window_pid))
    }
}

impl std::fmt::Display for Marker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[sbw:")?;
        match self.gui {
            Some(gui) => write!(f, "{gui}")?,
            None => f.write_str("*")?,
        }
        f.write_str(":")?;
        match self.window {
            Some(window) => write!(f, "{window}")?,
            None => f.write_str("*")?,
        }
        f.write_str("]")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WindowHint {
    Marker(Marker),
    Tag(String),
    Pid(i32),
    HostTty(i32),
}

fn is_app_wildcard(window: &Window) -> bool {
    window
        .tag
        .as_deref()
        .and_then(Marker::parse)
        .is_some_and(|m| m.window.is_none() && m.stands_for_app(window.pid))
}

fn hint_matches(hint: &WindowHint, window: &Window) -> bool {
    match hint {
        WindowHint::Marker(marker) => {
            // An app-granular window stands for every mux window of its GUI: `[sbw:GUI:*]`
            // Only the daemon's own window may carry it; a client-set tag must not.
            if is_app_wildcard(window) {
                return marker.stands_for_app(window.pid);
            }
            let tagged = window.tag.as_deref().and_then(Marker::parse);
            let titled = Marker::trailing(&window.title);
            [tagged, titled]
                .into_iter()
                .flatten()
                .any(|carried| marker.fits(carried, window.pid))
        }
        WindowHint::Tag(tag) => {
            window.title.ends_with(tag.as_str()) || window.tag.as_deref() == Some(tag.as_str())
        }
        WindowHint::Pid(pid) => window.pid == *pid,
        WindowHint::HostTty(_) => false,
    }
}

fn resolve(
    pane: &Pane,
    panes: &[Pane],
    windows: &[Window],
    depth: usize,
    seen: &mut Vec<i32>,
) -> Option<Route> {
    let WindowHint::HostTty(host) = &pane.window else {
        // The app-level window also matches; a single exact window beats it, and
        // when several exact windows claim the pane (equal markers) it stands in.
        let (wild, exact): (Vec<&Window>, Vec<&Window>) = windows
            .iter()
            .filter(|w| hint_matches(&pane.window, w))
            .partition(|w| is_app_wildcard(w));
        let window = match (&exact[..], &wild[..]) {
            ([window], _) | (_, [window]) => *window,
            _ => return None,
        };
        return Some(Route {
            chain: vec![pane.clone()],
            window: window.clone(),
        });
    };
    if depth >= 2 || seen.contains(host) {
        return None;
    }
    seen.push(pane.tty);
    let mut hosts = panes.iter().filter(|p| p.tty == *host);
    let (Some(outer), None) = (hosts.next(), hosts.next()) else {
        return None;
    };
    let mut route = resolve(outer, panes, windows, depth + 1, seen)?;
    route.chain.push(pane.clone());
    Some(route)
}

pub fn join(panes: &[Pane], windows: &[Window]) -> HashMap<Location, Route> {
    let mut out = HashMap::new();
    for pane in panes {
        if let Some(route) = resolve(pane, panes, windows, 0, &mut Vec::new()) {
            out.insert(pane.location(), route);
        }
    }
    out
}
