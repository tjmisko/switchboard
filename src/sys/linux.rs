//! Linux implementation of the `sys` API:
//!
//! - Processes are read from `/proc` through `procfs`.
//! - Exits are watched through a pidfd.
//! - Directory changes are watched through inotify.

use super::{ProcState, Stat};
use rustix::process::{Pid, PidfdFlags, Signal};
use std::collections::{HashMap, HashSet};
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use tokio::io::unix::AsyncFd;

pub type ExitWatch = AsyncFd<OwnedFd>;

/// Effective uid of a live process: the owner of its `/proc` entry.
pub fn uid(pid: i32) -> Option<u32> {
    procfs::process::Process::new(pid).ok()?.uid().ok()
}

pub fn stat(pid: i32) -> io::Result<Option<Stat>> {
    let stat = match procfs::process::Process::new(pid).and_then(|p| p.stat()) {
        Ok(stat) => stat,
        Err(procfs::ProcError::NotFound(_)) => return Ok(None),
        Err(error) => return Err(io::Error::other(error)),
    };
    let state = ProcState::from_char(stat.state)
        .ok_or_else(|| io::Error::other("unknown process state"))?;
    Ok(Some(Stat {
        pid: stat.pid,
        ppid: stat.ppid,
        tty: stat.tty_nr,
        starttime: stat.starttime,
        state,
        comm: stat.comm,
    }))
}

fn pids() -> Vec<i32> {
    let Ok(all) = procfs::process::all_processes() else {
        return Vec::new();
    };
    all.flatten().map(|p| p.pid).collect()
}

// A pid whose stat is reused between walks. Only processes without a tty that are
// past their first seconds are reused, and every entry is read again on a full walk.
struct Seen {
    stat: Stat,
    since: Instant,
}

struct Table {
    seen: HashMap<i32, Seen>,
    full_at: Option<Instant>,
}

static TABLE: std::sync::LazyLock<std::sync::Mutex<Table>> = std::sync::LazyLock::new(|| {
    std::sync::Mutex::new(Table {
        seen: HashMap::new(),
        full_at: None,
    })
});

const YOUNG: Duration = Duration::from_secs(2);
const FULL: Duration = Duration::from_secs(30);

pub fn processes() -> Vec<Stat> {
    let start = Instant::now();
    let pids = pids();
    let mut table = TABLE.lock().unwrap_or_else(|e| e.into_inner());
    let full = table.full_at.is_none_or(|at| at.elapsed() >= FULL);
    if full {
        table.full_at = Some(start);
    }
    let mut seen = HashMap::with_capacity(pids.len());
    let mut reads = 0;
    for pid in pids {
        let reuse = !full
            && table
                .seen
                .get(&pid)
                .is_some_and(|s| s.stat.tty == 0 && s.since.elapsed() >= YOUNG);
        if reuse && let Some(old) = table.seen.remove(&pid) {
            seen.insert(pid, old);
            continue;
        }
        reads += 1;
        let Ok(Some(stat)) = stat(pid) else { continue };
        let since = match table.seen.remove(&pid) {
            Some(old) if old.stat.starttime == stat.starttime => old.since,
            _ => start,
        };
        seen.insert(pid, Seen { stat, since });
    }
    table.seen = seen;
    let out: Vec<Stat> = table.seen.values().map(|s| s.stat.clone()).collect();
    crate::counters::add(&crate::counters::PROC_WALKS, 1);
    crate::counters::add(&crate::counters::PROC_WALK_PIDS, reads);
    crate::counters::since(&crate::counters::PROC_WALK_US, start);
    out
}

pub fn cwd(pid: i32) -> Option<PathBuf> {
    procfs::process::Process::new(pid).ok()?.cwd().ok()
}

pub fn cmdline(pid: i32) -> Option<Vec<String>> {
    crate::counters::add(&crate::counters::CMDLINE_READS, 1);
    procfs::process::Process::new(pid).ok()?.cmdline().ok()
}

pub fn environ(pid: i32) -> Option<Vec<u8>> {
    std::fs::read(format!("/proc/{pid}/environ")).ok()
}

pub(super) fn read_boot_id() -> io::Result<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
}

pub fn hostname() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|name| name.trim().to_owned())
        .unwrap_or_default()
}

pub fn tty_path(tty_nr: i32) -> Option<PathBuf> {
    let major = (tty_nr >> 8) & 0xfff;
    let minor = (tty_nr & 0xff) | ((tty_nr >> 12) & 0xfff00);
    (136..=143)
        .contains(&major)
        .then(|| PathBuf::from(format!("/dev/pts/{}", minor + (major - 136) * 256)))
}

pub fn lower_thread_priority() {
    if let Err(error) = rustix::process::setpriority_process(Some(rustix::thread::gettid()), 19) {
        eprintln!("switchboard: history writer priority unchanged: {error}");
    }
}

/// Directory for runtime files when `XDG_RUNTIME_DIR` is unset; Linux has none.
pub fn runtime_base() -> Option<PathBuf> {
    None
}

/// Where WezTerm keeps its `gui-sock-PID` sockets when `WEZTERM_UNIX_SOCKET` is unset.
pub fn wezterm_socket_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("wezterm"))
}

/// Root of the procfs tree, where per-process fd tables can be scanned.
pub fn proc_root() -> Option<&'static Path> {
    Some(Path::new("/proc"))
}

pub fn pidfd_open(pid: i32) -> io::Result<OwnedFd> {
    let pid = Pid::from_raw(pid).ok_or_else(|| io::Error::other("invalid PID"))?;
    Ok(rustix::process::pidfd_open(pid, PidfdFlags::NONBLOCK)?)
}

pub fn pidfd_send_signal(fd: &OwnedFd, signal: Signal) -> io::Result<()> {
    Ok(rustix::process::pidfd_send_signal(fd, signal)?)
}

// Sends libc's SIGRTMIN + offset. rustix's Signal must not carry libc real-time signals.
pub fn pidfd_send_rt_signal(fd: &OwnedFd, offset: i32) -> io::Result<()> {
    let signal = libc::SIGRTMIN()
        .checked_add(offset)
        .filter(|signal| offset >= 0 && *signal <= libc::SIGRTMAX());
    let Some(signal) = signal else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "real-time signal offset out of range",
        ));
    };
    // SAFETY: pidfd_send_signal(2) takes a pidfd, a signal number, a siginfo pointer and flags. `fd`
    // is borrowed for the call, the signal is in libc's SIGRTMIN..=SIGRTMAX, and a null siginfo with
    // zero flags asks the kernel to fill it in as for kill(2).
    let result = unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            signal,
            std::ptr::null::<libc::siginfo_t>(),
            0 as libc::c_uint,
        )
    };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Watch a process for exit; the returned fd is readable once it has exited.
/// None when the process is gone or no longer has `starttime`.
///
/// See `man 2 pidfd_open`.
pub fn watch_exit(pid: i32, starttime: u64) -> Option<ExitWatch> {
    let fd = pidfd_open(pid).ok()?;
    // Mismatch means a new process has replaced the one we meant to watch on this pid
    if stat(pid).ok()??.starttime != starttime {
        return None;
    }
    AsyncFd::new(fd).ok()
}

/// Inodes of the sockets a process holds open.
pub fn socket_inodes(pid: i32) -> HashSet<u64> {
    use procfs::process::FDTarget;
    let Ok(process) = procfs::process::Process::new(pid) else {
        return HashSet::new();
    };
    process
        .fd()
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|fd| match fd.target {
            FDTarget::Socket(inode) => Some(inode),
            _ => None,
        })
        .collect()
}

pub fn listening(pids: &[i32]) -> HashSet<i32> {
    let held: Vec<(i32, HashSet<u64>)> = pids
        .iter()
        .map(|pid| (*pid, socket_inodes(*pid)))
        .filter(|(_, inodes)| !inodes.is_empty())
        .collect();
    let Some((first, _)) = held.first() else {
        return HashSet::new();
    };
    let table = |name: &str| {
        std::fs::read_to_string(format!("/proc/{first}/net/{name}"))
            .or_else(|_| std::fs::read_to_string(format!("/proc/net/{name}")))
            .unwrap_or_default()
    };
    let listeners = listening_inodes(&table("tcp"), &table("tcp6"), &table("unix"));
    held.into_iter()
        .filter(|(_, inodes)| inodes.iter().any(|inode| listeners.contains(inode)))
        .map(|(pid, _)| pid)
        .collect()
}

pub fn listening_inodes(tcp: &str, tcp6: &str, unix: &str) -> HashSet<u64> {
    let mut out: HashSet<u64> = parse_unix_listeners(unix).into_keys().collect();
    for line in tcp.lines().skip(1).chain(tcp6.lines().skip(1)) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.get(3) != Some(&"0A") {
            continue;
        }
        if let Some(inode) = fields.get(9).and_then(|f| f.parse::<u64>().ok()) {
            out.insert(inode);
        }
    }
    out
}

pub fn started_ms(starttime: u64) -> Option<i64> {
    static BOOT: std::sync::OnceLock<Option<u64>> = std::sync::OnceLock::new();
    let boot = (*BOOT.get_or_init(|| procfs::boot_time_secs().ok()))?;
    let ticks = procfs::ticks_per_second();
    if ticks == 0 {
        return None;
    }
    let since_boot = u128::from(starttime) * 1000 / u128::from(ticks);
    i64::try_from(u128::from(boot) * 1000 + since_boot).ok()
}

/// Unconnected stream sockets a process holds, in table order. Abstract
/// sockets keep their leading `@`.
pub fn listening_unix_paths(pid: i32) -> Vec<PathBuf> {
    let inodes = socket_inodes(pid);
    let mut out = Vec::new();
    if inodes.is_empty() {
        return out;
    }
    for entry in procfs::net::unix().into_iter().flatten() {
        if entry.state == procfs::net::UnixState::UNCONNECTED
            && entry.socket_type == 1
            && inodes.contains(&entry.inode)
            && let Some(path) = entry.path
        {
            out.push(path);
        }
        if out.len() >= 4 {
            break;
        }
    }
    out
}

/// Inotify watch over directories, reporting only changes to the named files.
pub struct DirWatch {
    fd: AsyncFd<OwnedFd>,
    names: Vec<Vec<u8>>,
}

pub fn watch_dirs(dirs: &[&Path], names: Vec<Vec<u8>>) -> io::Result<DirWatch> {
    use rustix::fs::inotify;
    let notify = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)?;
    for path in dirs.iter().filter(|path| path.is_dir()) {
        inotify::add_watch(
            &notify,
            *path,
            inotify::WatchFlags::MOVED_TO
                | inotify::WatchFlags::CLOSE_WRITE
                | inotify::WatchFlags::CREATE
                | inotify::WatchFlags::DELETE,
        )?;
    }
    Ok(DirWatch {
        fd: AsyncFd::new(notify)?,
        names,
    })
}

impl DirWatch {
    /// Wait for events and report whether any touched a named file.
    pub async fn changed(&self) -> io::Result<bool> {
        let mut guard = self.fd.readable().await?;
        let changed = self.drain()?;
        guard.clear_ready();
        Ok(changed)
    }

    fn drain(&self) -> io::Result<bool> {
        let mut buf = [MaybeUninit::uninit(); 8192];
        let mut events = rustix::fs::inotify::Reader::new(self.fd.get_ref(), &mut buf);
        let mut changed = false;
        loop {
            match events.next() {
                Ok(event) => {
                    changed |= event
                        .file_name()
                        .is_none_or(|name| self.names.iter().any(|n| n == name.to_bytes()));
                }
                Err(rustix::io::Errno::AGAIN) => break,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(changed)
    }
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
