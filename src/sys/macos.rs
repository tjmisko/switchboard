use super::{ProcState, Stat};
use rustix::process::Signal;
use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, OsStr, c_void};
use std::os::unix::ffi::OsStrExt;
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

pub type ExitWatch = AsyncFd<OwnedFd>;

const NODEV: u32 = u32::MAX;

fn unsupported<T>() -> io::Result<T> {
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

fn pidinfo<T>(pid: i32, flavor: libc::c_int) -> io::Result<Option<T>> {
    let mut info = unsafe { std::mem::zeroed::<T>() };
    let size = std::mem::size_of::<T>() as libc::c_int;
    let read = unsafe { libc::proc_pidinfo(pid, flavor, 0, (&raw mut info).cast::<c_void>(), size) };
    if read == size {
        return Ok(Some(info));
    }
    let error = io::Error::last_os_error();
    if read == 0 && matches!(error.raw_os_error(), Some(libc::ESRCH) | Some(0)) {
        return Ok(None);
    }
    Err(error)
}

fn state_of(status: u32) -> ProcState {
    match status {
        libc::SRUN => ProcState::Running,
        libc::SSTOP => ProcState::Stopped,
        libc::SZOMB => ProcState::Zombie,
        _ => ProcState::Sleeping,
    }
}

fn c_chars(chars: &[libc::c_char]) -> String {
    let bytes: Vec<u8> = chars.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn stat(pid: i32) -> io::Result<Option<Stat>> {
    let Some(info) = pidinfo::<libc::proc_bsdinfo>(pid, libc::PROC_PIDTBSDINFO)? else {
        return Ok(None);
    };
    Ok(Some(Stat {
        pid: info.pbi_pid as i32,
        ppid: info.pbi_ppid as i32,
        tty: if info.e_tdev == NODEV { 0 } else { info.e_tdev as i32 },
        starttime: info.pbi_start_tvsec * 1_000_000 + info.pbi_start_tvusec,
        state: state_of(info.pbi_status),
        comm: c_chars(&info.pbi_comm),
    }))
}

pub fn pids() -> Vec<i32> {
    let size = std::mem::size_of::<i32>() as libc::c_int;
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let mut pids = vec![0i32; count as usize + 64];
    let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), pids.len() as libc::c_int * size) };
    pids.truncate(filled.max(0) as usize);
    pids.retain(|pid| *pid > 0);
    pids
}

pub fn cwd(pid: i32) -> Option<PathBuf> {
    let info = pidinfo::<libc::proc_vnodepathinfo>(pid, libc::PROC_PIDVNODEPATHINFO).ok()??;
    let path = unsafe { std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast::<u8>(), 1024) };
    let end = path.iter().position(|b| *b == 0)?;
    if end == 0 {
        return None;
    }
    Some(PathBuf::from(OsStr::from_bytes(&path[..end])))
}

/// Raw `KERN_PROCARGS2` buffer: argc, exec path, padding, argv, environment.
fn procargs(pid: i32) -> Option<Vec<u8>> {
    static ARGMAX: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let max = *ARGMAX.get_or_init(|| {
        let mut name = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let mut value = 0 as libc::c_int;
        let mut len = std::mem::size_of_val(&value);
        let result = unsafe {
            libc::sysctl(name.as_mut_ptr(), 2, (&raw mut value).cast(), &mut len, std::ptr::null_mut(), 0)
        };
        if result == 0 && value > 0 { value as usize } else { 1 << 20 }
    });
    let mut buf = vec![0u8; max];
    let mut len = buf.len();
    let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let result = unsafe {
        libc::sysctl(name.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0)
    };
    if result != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

/// Split a `KERN_PROCARGS2` buffer into argv and the NUL-terminated environment.
fn split_procargs(buf: &[u8]) -> Option<(Vec<String>, &[u8])> {
    let argc = i32::from_ne_bytes(buf.get(..4)?.try_into().ok()?);
    let mut rest = &buf[4..];
    rest = &rest[rest.iter().position(|b| *b == 0)?..];
    rest = &rest[rest.iter().position(|b| *b != 0).unwrap_or(rest.len())..];
    let mut args = Vec::new();
    for _ in 0..argc.max(0) {
        let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        args.push(String::from_utf8_lossy(&rest[..end]).into_owned());
        rest = &rest[(end + 1).min(rest.len())..];
    }
    let used = rest.iter().rposition(|b| *b != 0).map_or(0, |last| last + 2);
    Some((args, &rest[..used.min(rest.len())]))
}

pub fn cmdline(pid: i32) -> Option<Vec<String>> {
    Some(split_procargs(&procargs(pid)?)?.0)
}

pub fn environ(pid: i32) -> Option<Vec<u8>> {
    let buf = procargs(pid)?;
    Some(split_procargs(&buf)?.1.to_vec())
}

pub(super) fn read_boot_id() -> io::Result<String> {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    let result = unsafe {
        libc::sysctlbyname(c"kern.bootsessionuuid".as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0)
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let text = CStr::from_bytes_until_nul(&buf[..len]).map_err(io::Error::other)?;
    Ok(text.to_string_lossy().into_owned())
}

pub fn hostname() -> String {
    let mut buf = [0 as libc::c_char; 256];
    if unsafe { libc::gethostname(buf.as_mut_ptr(), buf.len()) } != 0 {
        return String::new();
    }
    buf[buf.len() - 1] = 0;
    c_chars(&buf)
}

pub fn tty_path(tty: i32) -> Option<PathBuf> {
    if tty == 0 {
        return None;
    }
    let name = unsafe { libc::devname(tty as libc::dev_t, libc::S_IFCHR) };
    if name.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned();
    // devname answers "#C<major>,<minor>" for a device with no node
    let path = PathBuf::from("/dev").join(&name);
    (!name.starts_with('#') && path.exists()).then_some(path)
}

/// Background-priority the calling thread. Darwin's thread background class
/// lowers CPU and disk priority together, the closest match to nice 19.
pub fn lower_thread_priority() {
    if unsafe { libc::setpriority(libc::PRIO_DARWIN_THREAD, 0, 1) } != 0 {
        eprintln!("switchboard: history writer priority unchanged: {}", io::Error::last_os_error());
    }
}

/// Per-user private temp directory, independent of `TMPDIR`.
pub fn runtime_base() -> Option<PathBuf> {
    let mut buf = [0 as libc::c_char; libc::PATH_MAX as usize];
    let len = unsafe { libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, buf.as_mut_ptr(), buf.len()) };
    if len == 0 || len > buf.len() {
        return None;
    }
    Some(PathBuf::from(c_chars(&buf).trim_end_matches('/')))
}

pub fn proc_root() -> Option<&'static Path> {
    None
}

pub fn pidfd_open(_pid: i32) -> io::Result<OwnedFd> {
    unsupported()
}

pub fn pidfd_send_signal(_fd: &OwnedFd, _signal: Signal) -> io::Result<()> {
    unsupported()
}

/// Watch a process for exit with a kqueue `EVFILT_PROC`/`NOTE_EXIT`; the returned
/// fd is readable once it has exited. None when the process is gone or no longer
/// has `starttime`.
pub fn watch_exit(pid: i32, starttime: u64) -> Option<ExitWatch> {
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return None;
    }
    let kq = unsafe { OwnedFd::from_raw_fd(kq) };
    let change = libc::kevent {
        ident: pid as libc::uintptr_t,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    let registered = unsafe {
        libc::kevent(std::os::fd::AsRawFd::as_raw_fd(&kq), &change, 1, std::ptr::null_mut(), 0, std::ptr::null())
    };
    if registered < 0 {
        return None;
    }
    // Mismatch means a new process has replaced the one we meant to watch on this pid
    if stat(pid).ok()??.starttime != starttime {
        return None;
    }
    // A kqueue cannot be watched for writability, so register read interest only
    AsyncFd::with_interest(kq, Interest::READABLE).ok()
}

pub fn socket_inodes(_pid: i32) -> HashSet<u64> {
    HashSet::new()
}

pub fn unix_listeners() -> HashMap<u64, PathBuf> {
    HashMap::new()
}

/// Directory watching is Linux-only; `watch_dirs` always fails here.
pub struct DirWatch;

pub fn watch_dirs(_dirs: &[&Path], _names: &'static [&'static [u8]]) -> io::Result<DirWatch> {
    unsupported()
}

impl DirWatch {
    pub async fn changed(&self) -> io::Result<bool> {
        std::future::pending().await
    }
}

#[cfg(test)]
mod tests {
    use super::split_procargs;

    #[test]
    fn should_split_argv_and_environ_when_the_buffer_is_procargs2() {
        let mut buf = 2i32.to_ne_bytes().to_vec();
        buf.extend(b"/bin/claude\0\0\0claude\0--resume\0A=1\0B=\0\0\0");
        let (args, env) = split_procargs(&buf).unwrap();
        assert_eq!(args, ["claude", "--resume"]);
        assert_eq!(env, b"A=1\0B=\0");
    }

    #[test]
    fn should_return_no_environ_when_the_buffer_ends_after_argv() {
        let mut buf = 1i32.to_ne_bytes().to_vec();
        buf.extend(b"/bin/sh\0\0sh\0");
        let (args, env) = split_procargs(&buf).unwrap();
        assert_eq!(args, ["sh"]);
        assert!(env.is_empty());
    }
}
