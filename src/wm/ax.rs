//! Window addresses and raise order for the Accessibility desktop.

use std::io;

pub fn app_address(pid: i32) -> String {
    format!("pid:{pid}")
}

pub fn parse_app_address(address: &str) -> Option<i32> {
    let digits = address.strip_prefix("pid:")?;
    if digits.is_empty() || digits.len() > 10 || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    digits.parse().ok().filter(|pid| *pid > 0)
}

/// `ax:PID:MARKER`: the window of `pid` whose title ends with `MARKER`. A marker, not
/// the whole title, because titles change as an agent works and markers do not.
pub fn ax_address(pid: i32, marker: &str) -> String {
    format!("ax:{pid}:{marker}")
}

pub fn parse_ax_address(address: &str) -> Option<(i32, &str)> {
    let (digits, marker) = address.strip_prefix("ax:")?.split_once(':')?;
    let pid = parse_app_address(&format!("pid:{digits}"))?;
    (!marker.is_empty()).then_some((pid, marker))
}

/// Address of the focused window of a front-most terminal, from its title; app
/// level when the window is unmarked or unknown.
pub fn focused_address(pid: i32, title: Option<&str>) -> String {
    title
        .and_then(crate::route::Marker::trailing)
        .map_or_else(|| app_address(pid), |marker| ax_address(pid, &marker.to_string()))
}

/// Whether the front-most window `active` satisfies a focus aimed at `pending`. The
/// two may differ in granularity: an app-level address stands for any window of its
/// app, and an unmarked focused window can only be told apart at app level.
pub fn addresses_agree(pending: &str, active: &str) -> bool {
    if pending == active {
        return true;
    }
    let app_of = |address: &str| parse_app_address(address).or_else(|| parse_ax_address(address).map(|(pid, _)| pid));
    let one_app_level = parse_app_address(pending).is_some() != parse_app_address(active).is_some();
    one_app_level && app_of(pending).is_some() && app_of(pending) == app_of(active)
}

/// How a window came forward, which decides whether its app still needs activating.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Raised {
    /// Raised within its app; the app is activated next.
    InPlace,
    /// Reached through the Window menu after activating the app, switching Spaces.
    /// Activating again could bring back the app's window on the old Space.
    ThroughMenu,
}

/// Raise a window Accessibility lists; one it does not list is on another Space, where
/// only its Window menu entry reaches it. The app is activated before the press,
/// because an inactive app does not reliably switch Spaces for its window.
pub fn raise_or_press(
    pid: i32,
    marker: &str,
    raise: impl Fn(i32, &str) -> io::Result<()>,
    activate: impl Fn(i32) -> io::Result<()>,
    press: impl Fn(i32, &str) -> io::Result<()>,
) -> io::Result<Raised> {
    match raise(pid, marker) {
        Ok(()) => Ok(Raised::InPlace),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            activate(pid)?;
            press(pid, marker)?;
            Ok(Raised::ThroughMenu)
        }
        Err(error) => Err(error),
    }
}

// Deeper than any shell, login and multiplexer chain under a terminal app.
const OWNER_DEPTH: usize = 32;

// Activate the nearest app among `pid` and its ancestors: the terminal a session runs
// in when no pane or window route reaches it.
pub fn activate_owner(
    pid: i32,
    parent: impl Fn(i32) -> Option<i32>,
    activate: impl Fn(i32) -> io::Result<()>,
) -> io::Result<i32> {
    let mut at = pid;
    for _ in 0..OWNER_DEPTH {
        if at <= 1 {
            break;
        }
        if activate(at).is_ok() {
            return Ok(at);
        }
        let Some(next) = parent(at) else {
            break;
        };
        at = next;
    }
    Err(io::Error::other("no app owns the session"))
}

/// Raise the window, then activate the app, so the app's previous main window does
/// not flash in front. A raise that fails is logged, not fatal: the pane switch
/// and the activation still happened, and focus confirmation reports what landed.
pub fn focus_with(
    address: &str,
    activate: impl Fn(i32) -> io::Result<()>,
    raise: impl Fn(i32, &str) -> io::Result<Raised>,
) -> io::Result<()> {
    if let Some((pid, marker)) = parse_ax_address(address) {
        let raised = raise(pid, marker);
        if matches!(raised, Ok(Raised::ThroughMenu)) {
            return Ok(());
        }
        activate(pid)?;
        if let Err(error) = raised {
            eprintln!("switchboard: raising {address} failed, the app is in front: {error}");
        }
        return Ok(());
    }
    let pid = parse_app_address(address).ok_or_else(|| io::Error::other("invalid window address"))?;
    activate(pid)
}
