//! The only module that touches OS process interfaces: procfs, pidfd,
//! libproc, sysctl, kqueue. Everything else calls the functions below.

use std::collections::HashMap;
use std::path::PathBuf;

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "linux")]
pub use linux::*;
#[cfg(target_os = "macos")]
pub use macos::*;

/// Process state with the Linux `/proc/PID/stat` letters, which are also the wire bytes.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ProcState {
    Running,
    Sleeping,
    Waiting,
    Zombie,
    Stopped,
    Tracing,
    Dead,
    Wakekill,
    Waking,
    Parked,
    Idle,
}

impl ProcState {
    pub fn from_char(c: char) -> Option<Self> {
        Some(match c {
            'R' => Self::Running,
            'S' => Self::Sleeping,
            'D' => Self::Waiting,
            'Z' => Self::Zombie,
            'T' => Self::Stopped,
            't' => Self::Tracing,
            'X' | 'x' => Self::Dead,
            'K' => Self::Wakekill,
            'W' => Self::Waking,
            'P' => Self::Parked,
            'I' => Self::Idle,
            _ => return None,
        })
    }

    pub fn to_char(self) -> char {
        match self {
            Self::Running => 'R',
            Self::Sleeping => 'S',
            Self::Waiting => 'D',
            Self::Zombie => 'Z',
            Self::Stopped => 'T',
            Self::Tracing => 't',
            Self::Dead => 'X',
            Self::Wakekill => 'K',
            Self::Waking => 'W',
            Self::Parked => 'P',
            Self::Idle => 'I',
        }
    }
}

/// One process read at one instant. `starttime` is an opaque per-lifetime token.
/// `tty` is the device number of the controlling terminal, 0 for none.
#[derive(Debug, Clone)]
pub struct Stat {
    pub pid: i32,
    pub ppid: i32,
    pub tty: i32,
    pub starttime: u64,
    pub state: ProcState,
    pub comm: String,
}

/// One window of an application as the Accessibility API reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AxWindow {
    pub title: String,
    pub focused: bool,
    pub main: bool,
}

/// Window-menu titles whose marker no listed window carries, as unfocused windows: the
/// windows Accessibility cannot see because they are on another Space.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn other_space_windows(listed: &[AxWindow], menu: Vec<String>) -> Vec<AxWindow> {
    let marker = |title: &str| crate::wm::title_marker(title).map(str::to_owned);
    let known: std::collections::HashSet<String> = listed.iter().filter_map(|w| marker(&w.title)).collect();
    let mut seen = std::collections::HashSet::new();
    menu.into_iter()
        .filter(|title| marker(title).is_some_and(|m| !known.contains(&m) && seen.insert(m)))
        .map(|title| AxWindow { title, focused: false, main: false })
        .collect()
}

/// What the menu-bar board needs from the host process; see `board::run`.
pub struct Hooks {
    /// Called on every refresh tick; a frame replaces what the bar shows.
    pub poll: Box<dyn FnMut() -> Option<crate::board::Frame>>,
    pub act: Box<dyn Fn(crate::board::Action)>,
}

pub fn boot_id() -> u128 {
    static BOOT: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *BOOT.get_or_init(|| {
        let value = read_boot_id().expect("read boot identity");
        u128::from_str_radix(&value.trim().replace('-', ""), 16).expect("parse boot identity")
    })
}

/// Listening unix sockets from a `/proc/net/unix` table, keyed by inode.
pub fn parse_unix_listeners(table: &str) -> HashMap<u64, PathBuf> {
    const LISTENING: u32 = 0x10000;
    let mut out = HashMap::new();
    for line in table.lines().skip(1) {
        let mut fields = line.splitn(8, ' ');
        let (Some(flags), Some(inode), Some(path)) = (
            fields.nth(3).and_then(|f| u32::from_str_radix(f, 16).ok()),
            fields.nth(2).and_then(|f| f.parse::<u64>().ok()),
            fields.next(),
        ) else {
            continue;
        };
        if flags & LISTENING == 0 || !path.starts_with('/') {
            continue;
        }
        out.insert(inode, PathBuf::from(path));
    }
    out
}
