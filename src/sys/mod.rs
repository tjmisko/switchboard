//! The OS boundary. Process and desktop facts come from here and nowhere else:
//! procfs, pidfd and inotify on Linux; sysctl, libproc, kqueue, CoreGraphics, the
//! Carbon process manager and Accessibility on macOS. Each OS answers the whole API.
//! A capability the OS lacks answers `None`, an empty list or `Unsupported`, so no
//! caller carries a `#[cfg]`.

#[cfg(all(target_os = "linux", feature = "attention"))]
pub mod idle;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;

use os::read_boot_id;
pub use os::{
    ExitWatch, cmdline, cwd, environ, hostname, listening, lower_thread_priority, runtime_base,
    started_ms, stat, tty_path, uid, watch_exit,
};

static LAST: std::sync::Mutex<Option<(std::time::Instant, std::sync::Arc<[Stat]>)>> =
    std::sync::Mutex::new(None);

pub const RECENT: std::time::Duration = std::time::Duration::from_secs(3);

pub fn processes() -> std::sync::Arc<[Stat]> {
    let stats: std::sync::Arc<[Stat]> = os::processes().into();
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) =
        Some((std::time::Instant::now(), stats.clone()));
    stats
}

pub fn recent(age: std::time::Duration) -> std::sync::Arc<[Stat]> {
    if let Some((at, stats)) = LAST.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && at.elapsed() < age
    {
        return stats.clone();
    }
    processes()
}

pub fn child_var(
    stats: &[Stat],
    parent: i32,
    name: &str,
    environ: impl Fn(i32) -> Option<Vec<u8>>,
) -> Option<String> {
    stats
        .iter()
        .filter(|stat| stat.ppid == parent)
        .find_map(|stat| {
            environ(stat.pid)?.split(|b| *b == 0).find_map(|entry| {
                let value = entry.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
                String::from_utf8(value.to_vec()).ok()
            })
        })
}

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

pub fn boot_id() -> u128 {
    static BOOT: std::sync::OnceLock<u128> = std::sync::OnceLock::new();
    *BOOT.get_or_init(|| {
        let value = read_boot_id().expect("read boot identity");
        u128::from_str_radix(&value.trim().replace('-', ""), 16).expect("parse boot identity")
    })
}
