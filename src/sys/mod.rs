//! The OS boundary. Process and desktop facts come from here and nowhere else:
//! procfs, pidfd and inotify on Linux; sysctl, libproc, kqueue, CoreGraphics, the
//! Carbon process manager and Accessibility on macOS; a stub on Windows for now.
//! What Linux and macOS share (users, file modes, process groups, signals) is in
//! `unix`. Each OS answers the whole API. A capability the OS lacks answers `None`,
//! an empty list or `Unsupported`, so no caller carries a `#[cfg]`.

#[cfg(all(target_os = "linux", feature = "attention"))]
pub mod idle;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as os;
#[cfg(target_os = "macos")]
use macos as os;
#[cfg(windows)]
use windows as os;

use os::read_boot_id;
pub use os::{
    cmdline, cwd, environ, hostname, listening, lower_thread_priority, runtime_base, started_ms,
    stat, tty_path, uid,
};
pub use shared::{
    ProcessGroup, exec, file_identity, home_dir, is_executable, is_socket, open_nonblocking,
    open_own_tty, own_uid, parent_pid, path_bytes, path_from_bytes, private_dir,
    private_dirs_create, private_file, random_bytes, same_user, shell_command, shutdown_signal,
    spawn_detached, spawn_group, tty_number,
};
#[cfg(unix)]
use unix as shared;
#[cfg(windows)]
use windows as shared;

/// Readiness for one process's exit.
pub struct ExitWatch(os::ExitWatch);

impl ExitWatch {
    /// Resolves once the process has exited.
    pub async fn exited(&self) -> std::io::Result<()> {
        shared::exited(&self.0).await
    }
}

/// Watch a process for exit. None when the process is gone, no longer has
/// `starttime`, or the OS cannot watch it.
pub fn watch_exit(pid: i32, starttime: u64) -> Option<ExitWatch> {
    os::watch_exit(pid, starttime).map(ExitWatch)
}

/// Whether `path` lies under one of `roots`, compared by whole components and
/// ignoring ASCII case (Windows paths are case-insensitive). A path with a `..`
/// component is never under a root, and neither is a relative path. Lexical only:
/// links are not resolved. Pure, so it is tested on every OS; only Windows uses it.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_under_any_root(path: &std::path::Path, roots: &[std::path::PathBuf]) -> bool {
    use std::path::Component;
    let parts = |p: &std::path::Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_ascii_lowercase())
            .collect()
    };
    if !path.is_absolute() {
        return false;
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return false;
    }
    let path = parts(path);
    roots.iter().any(|root| {
        let root = parts(root);
        !root.is_empty() && path.starts_with(&root)
    })
}

/// What changes when a file is replaced or rewritten: its identity (the inode on
/// Unix), modification time and length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub identity: u64,
    pub modified: std::time::SystemTime,
    pub len: u64,
}

pub fn file_stamp(path: &std::path::Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some(FileStamp {
        identity: file_identity(&meta),
        modified: meta.modified().ok()?,
        len: meta.len(),
    })
}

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
/// `tty` is the device number of the controlling terminal, 0 for none. Windows has
/// no tty; there it is to carry the pid of the pane's root process (see
/// `docs/windows-port.md`).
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

#[cfg(test)]
mod tests {
    use super::is_under_any_root;
    use std::path::{Path, PathBuf};

    fn roots() -> Vec<PathBuf> {
        vec![
            PathBuf::from("/users/a/appdata/local"),
            PathBuf::from("/users/a"),
        ]
    }

    #[test]
    fn should_accept_a_path_when_it_is_under_a_root() {
        assert!(is_under_any_root(
            Path::new("/users/a/appdata/local/switchboard/x"),
            &roots()
        ));
        assert!(is_under_any_root(
            Path::new("/users/a/.local/state"),
            &roots()
        ));
        assert!(is_under_any_root(Path::new("/users/a"), &roots()));
    }

    #[test]
    fn should_ignore_case_when_comparing_components() {
        assert!(is_under_any_root(
            Path::new("/USERS/A/AppData/Local/x"),
            &roots()
        ));
    }

    #[test]
    fn should_refuse_a_path_when_it_is_outside_every_root() {
        assert!(!is_under_any_root(
            Path::new("/users/public/switchboard"),
            &roots()
        ));
        assert!(!is_under_any_root(
            Path::new("/run/user/1000/switchboard"),
            &roots()
        ));
    }

    #[test]
    fn should_refuse_a_sibling_when_it_only_shares_a_name_prefix() {
        assert!(!is_under_any_root(Path::new("/users/ab/x"), &roots()));
    }

    #[test]
    fn should_refuse_a_path_when_it_climbs_out_with_parent_components() {
        assert!(!is_under_any_root(
            Path::new("/users/a/../public/x"),
            &roots()
        ));
    }

    #[test]
    fn should_refuse_a_relative_path_when_checking_roots() {
        assert!(!is_under_any_root(Path::new("users/a/x"), &roots()));
        assert!(!is_under_any_root(Path::new(""), &roots()));
    }

    #[test]
    fn should_refuse_every_path_when_there_are_no_roots_or_an_empty_root() {
        assert!(!is_under_any_root(Path::new("/users/a"), &[]));
        assert!(!is_under_any_root(Path::new("/users/a"), &[PathBuf::new()]));
    }
}
