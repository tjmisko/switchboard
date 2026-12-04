//! foot and Alacritty: panes found from the ptys the terminal holds.

use super::{OnFailure, Pane, PaneHandle, Spec, Terminal};
use crate::route::WindowHint;
use std::time::Duration;

pub(crate) const FOOT: Spec = Spec {
    name: "foot",
    process: "foot",
    window_classes: &["foot", "footclient"],
    on_failure: OnFailure::FailRefresh,
    raises_own_window: false,
};

pub(crate) const ALACRITTY: Spec = Spec {
    name: "alacritty",
    process: "alacritty",
    window_classes: &["alacritty"],
    on_failure: OnFailure::FailRefresh,
    raises_own_window: false,
};

const PTMX: &str = "/dev/ptmx";
const SCAN_TTL: Duration = Duration::from_millis(250);
const MAX_FDS: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PtyScan {
    pub ptys: Vec<u32>,
    pub tag: Option<String>,
}

pub fn parse_tty_index(fdinfo: &str) -> Option<u32> {
    fdinfo
        .lines()
        .find_map(|line| line.strip_prefix("tty-index:"))?
        .trim()
        .parse()
        .ok()
}

pub fn pts_number(index: u32) -> i32 {
    let major = 136 + index / 256;
    let minor = index % 256;
    ((major << 8) | minor) as i32
}

pub fn parse_toplevel_tag(cmdline: &[u8]) -> Option<String> {
    let mut args = cmdline.split(|b| *b == 0).map(String::from_utf8_lossy);
    let mut tag = None;
    while let Some(arg) = args.next() {
        if let Some(value) = arg.strip_prefix("--toplevel-tag=") {
            tag = Some(value.to_string());
        } else if arg == "--toplevel-tag" {
            tag = args.next().map(|value| value.into_owned());
        }
    }
    tag.filter(|tag| !tag.is_empty())
}

pub fn scan_pty_owner(proc_root: &std::path::Path, pid: i32) -> PtyScan {
    let base = proc_root.join(pid.to_string());
    let mut ptys = Vec::new();
    if let Ok(entries) = std::fs::read_dir(base.join("fd")) {
        for entry in entries.flatten().take(MAX_FDS) {
            let is_master = std::fs::read_link(entry.path())
                .is_ok_and(|target| target == std::path::Path::new(PTMX));
            if !is_master {
                continue;
            }
            let info = std::fs::read_to_string(base.join("fdinfo").join(entry.file_name()));
            if let Some(index) = info.ok().as_deref().and_then(parse_tty_index) {
                ptys.push(index);
            }
        }
    }
    ptys.sort_unstable();
    ptys.dedup();
    let tag = std::fs::read(base.join("cmdline"))
        .ok()
        .and_then(|bytes| parse_toplevel_tag(&bytes));
    PtyScan { ptys, tag }
}

pub(super) fn cached_scan(pid: i32) -> PtyScan {
    use std::{
        collections::HashMap,
        sync::{Mutex, OnceLock},
        time::Instant,
    };
    static CACHE: OnceLock<Mutex<HashMap<i32, (Instant, PtyScan)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    let mut cache = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, scan)) = cache.get(&pid)
        && at.elapsed() < SCAN_TTL
    {
        return scan.clone();
    }
    let scan = crate::sys::linux::proc_root()
        .map(|root| scan_pty_owner(root, pid))
        .unwrap_or_default();
    cache.retain(|_, (at, _)| at.elapsed() < SCAN_TTL);
    cache.insert(pid, (Instant::now(), scan.clone()));
    scan
}

pub fn pty_owner_panes(
    terminal: Terminal,
    windows: &[crate::wm::Window],
    scan: impl Fn(i32) -> PtyScan,
) -> Vec<Pane> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for window in windows {
        if !terminal.owns_window(&window.class) || !seen.insert(window.pid) {
            continue;
        }
        let mine: Vec<_> = windows.iter().filter(|w| w.pid == window.pid).collect();
        let [only] = mine.as_slice() else {
            continue;
        };
        let PtyScan { ptys, tag } = scan(window.pid);
        let hint = match tag {
            Some(tag) if terminal == Terminal::Foot && only.tag.as_deref() == Some(&tag) => {
                WindowHint::Tag(tag)
            }
            _ => WindowHint::Pid(window.pid),
        };
        // Several ptys are tabs of the one window; which tab is in front is unknown.
        out.extend(ptys.iter().map(|index| Pane {
            tty: pts_number(*index),
            terminal,
            handle: PaneHandle::Window,
            window: hint.clone(),
            focused: ptys.len() == 1,
            tab: 0,
            col: 0,
            row: 0,
            title: only.title.clone(),
        }));
    }
    out
}
