use super::{Hooks, ProcState, Stat};
use rustix::process::{Pid, PidfdFlags, Signal};
use std::collections::HashSet;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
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
    let state = ProcState::from_char(stat.state).ok_or_else(|| io::Error::other("unknown process state"))?;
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

pub fn processes() -> Vec<Stat> {
    pids().into_iter().filter_map(|pid| stat(pid).ok()?).collect()
}

pub fn cwd(pid: i32) -> Option<PathBuf> {
    procfs::process::Process::new(pid).ok()?.cwd().ok()
}

pub fn cmdline(pid: i32) -> Option<Vec<String>> {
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
    (136..=143).contains(&major).then(|| PathBuf::from(format!("/dev/pts/{}", minor + (major - 136) * 256)))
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

/// No application-level focus on Linux; the window manager answers instead.
pub fn frontmost_pid() -> Option<i32> {
    None
}

pub fn activate_app(_pid: i32) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
}

/// No Accessibility API on Linux; the window manager lists and raises windows.
pub fn ax_trusted(_prompt: bool) -> bool {
    false
}

pub fn ax_windows(_pid: i32, _front: bool) -> io::Result<Vec<super::AxWindow>> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
}

pub fn ax_focused_title(_pid: i32) -> io::Result<Option<String>> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
}

pub fn ax_raise(_pid: i32, _title_suffix: &str) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
}

pub fn ax_press_menu_window(_pid: i32, _title_suffix: &str) -> io::Result<()> {
    Err(io::Error::new(io::ErrorKind::Unsupported, "unsupported"))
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
    names: &'static [&'static [u8]],
}

pub fn watch_dirs(dirs: &[&Path], names: &'static [&'static [u8]]) -> io::Result<DirWatch> {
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
    Ok(DirWatch { fd: AsyncFd::new(notify)?, names })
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
                        .is_none_or(|name| self.names.contains(&name.to_bytes()));
                }
                Err(rustix::io::Errno::AGAIN) => break,
                Err(error) => return Err(error.into()),
            }
        }
        Ok(changed)
    }
}

pub fn run_hotkeys(_keys: &[(u32, u32)], _on_press: impl Fn(usize) + 'static) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "global hotkeys are macOS only; bind keys in the compositor",
    ))
}

pub fn run_ui(_hotkeys: &[(u32, u32)], _on_press: impl Fn(usize) + 'static, _hooks: Hooks) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "the menu-bar board is macOS only; use the Waybar module",
    ))
}

/// Width in points of `text` in the chip font.
pub fn text_width(text: &str) -> f64 {
    text.chars().count() as f64 * 6.
}

pub fn open_url(_url: &str) -> io::Result<()> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}
