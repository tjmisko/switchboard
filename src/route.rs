//! Joins panes to windows.

use crate::{
    model::location::Location,
    terminal::Pane,
    wm::Window,
};
pub use crate::terminal::Marker;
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
