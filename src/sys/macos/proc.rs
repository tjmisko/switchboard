//! Processes through sysctl and libproc, exits through kqueue, and the per-user
//! paths the daemon needs.

use crate::sys::{ProcState, Stat};
use std::cell::RefCell;
use std::ffi::{CStr, OsStr, c_char, c_int, c_void};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

pub type ExitWatch = AsyncFd<OwnedFd>;

const QOS_CLASS_UTILITY: u32 = 0x11;

// SAFETY: these match the declarations in <pthread/qos.h> and <stdlib.h>.
unsafe extern "C" {
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: c_int) -> c_int;

    // The thread-safe form of devname; libc declares only the static-buffer one.
    fn devname_r(dev: libc::dev_t, mode: libc::mode_t, buf: *mut c_char, len: c_int)
    -> *mut c_char;
}

/// `sizeof(struct kinfo_proc)`; libc has no binding, so records are read by offset.
const KINFO_PROC_SIZE: usize = 648;
const OFFSET_STARTTIME_SEC: usize = 0;
const OFFSET_STARTTIME_USEC: usize = 8;
const OFFSET_STATUS: usize = 36;
const OFFSET_PID: usize = 40;
const OFFSET_COMM: usize = 243;
const OFFSET_UID: usize = 420;
const OFFSET_PPID: usize = 560;
const OFFSET_TDEV: usize = 572;
const COMM_LEN: usize = 17;
const NODEV: i32 = -1;
const _: () = assert!(OFFSET_COMM + COMM_LEN <= OFFSET_PPID && OFFSET_TDEV + 4 <= KINFO_PROC_SIZE);

// Private, so `field` reads only these integer types.
trait Integer: Copy {}
impl Integer for i8 {}
impl Integer for i16 {}
impl Integer for i32 {}
impl Integer for i64 {}
impl Integer for u32 {}

fn field<T: Integer>(record: &[u8], offset: usize) -> T {
    assert!(offset + std::mem::size_of::<T>() <= record.len());
    // SAFETY: the assert keeps the read inside `record` and the read is unaligned; every caller reads an
    // integer type, for which any bytes are valid.
    unsafe { record.as_ptr().add(offset).cast::<T>().read_unaligned() }
}

fn state_of(status: i8) -> ProcState {
    match status as u32 {
        libc::SRUN => ProcState::Running,
        libc::SSTOP => ProcState::Stopped,
        libc::SZOMB => ProcState::Zombie,
        _ => ProcState::Sleeping,
    }
}

/// None for a process still being created (SIDL), which has no stable identity yet.
fn parse_record(record: &[u8]) -> Option<Stat> {
    let status = field::<i8>(record, OFFSET_STATUS);
    if status as u32 == libc::SIDL {
        return None;
    }
    let comm = &record[OFFSET_COMM..OFFSET_COMM + COMM_LEN];
    let comm = &comm[..comm.iter().position(|b| *b == 0).unwrap_or(COMM_LEN)];
    let tdev = field::<i32>(record, OFFSET_TDEV);
    let seconds = field::<i64>(record, OFFSET_STARTTIME_SEC) as u64;
    let micros = field::<i32>(record, OFFSET_STARTTIME_USEC) as u64;
    Some(Stat {
        pid: field(record, OFFSET_PID),
        ppid: field(record, OFFSET_PPID),
        tty: if tdev == NODEV { 0 } else { tdev },
        starttime: seconds * 1_000_000 + micros,
        state: state_of(status),
        comm: String::from_utf8_lossy(comm).into_owned(),
    })
}

fn sysctl_bytes(mib: &mut [c_int], buf: Option<&mut Vec<u8>>, len: &mut usize) -> io::Result<()> {
    let (ptr, newp) = match buf {
        Some(buf) => {
            *len = (*len).min(buf.len());
            (buf.as_mut_ptr().cast::<c_void>(), std::ptr::null_mut())
        }
        None => (std::ptr::null_mut(), std::ptr::null_mut()),
    };
    // SAFETY: `mib` holds the `mib.len()` ints passed; `ptr` is null or `buf`'s storage, and `*len` was
    // clamped above to `buf.len()`, so the kernel writes at most that many bytes.
    let result = unsafe { libc::sysctl(mib.as_mut_ptr(), mib.len() as u32, ptr, len, newp, 0) };
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Raw `kinfo_proc` records for a `KERN_PROC` query. The size is asked first and
/// padded by a tenth; a process list that grows in between retries on ENOMEM.
fn kinfo_procs(selector: c_int, argument: c_int) -> io::Result<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, selector, argument];
    for _ in 0..8 {
        let mut len = 0;
        sysctl_bytes(&mut mib, None, &mut len)?;
        if len == 0 {
            return Ok(Vec::new());
        }
        let mut buf = vec![0u8; len + len / 10];
        let mut len = buf.len();
        match sysctl_bytes(&mut mib, Some(&mut buf), &mut len) {
            Ok(()) => {
                buf.truncate(len / KINFO_PROC_SIZE * KINFO_PROC_SIZE);
                return Ok(buf);
            }
            Err(error) if error.raw_os_error() == Some(libc::ENOMEM) => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("process list kept growing"))
}

pub fn stat(pid: i32) -> io::Result<Option<Stat>> {
    let records = kinfo_procs(libc::KERN_PROC_PID, pid)?;
    Ok(records
        .as_chunks::<KINFO_PROC_SIZE>()
        .0
        .iter()
        .find_map(|record| parse_record(record))
        .filter(|stat| stat.pid == pid))
}

/// Effective uid of a live process (`kp_eproc.e_ucred.cr_uid`).
pub fn uid(pid: i32) -> Option<u32> {
    let records = kinfo_procs(libc::KERN_PROC_PID, pid).ok()?;
    let record = records
        .as_chunks::<KINFO_PROC_SIZE>()
        .0
        .iter()
        .find(|r| field::<i32>(r.as_slice(), OFFSET_PID) == pid)?;
    Some(field::<u32>(record.as_slice(), OFFSET_UID))
}

/// Every process of the current user, in one call.
pub fn processes() -> Vec<Stat> {
    // SAFETY: geteuid takes no arguments and cannot fail.
    let uid = unsafe { libc::geteuid() } as c_int;
    let Ok(records) = kinfo_procs(libc::KERN_PROC_UID, uid) else {
        return Vec::new();
    };
    records
        .as_chunks::<KINFO_PROC_SIZE>()
        .0
        .iter()
        .filter_map(|record| parse_record(record))
        .collect()
}

pub fn cwd(pid: i32) -> Option<PathBuf> {
    // SAFETY: `proc_vnodepathinfo` is plain C data, for which all-zero bytes are valid.
    let mut info = unsafe { std::mem::zeroed::<libc::proc_vnodepathinfo>() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as c_int;
    // SAFETY: `info` is writable for `size` bytes, the size passed.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast::<c_void>(),
            size,
        )
    };
    if read != size {
        return None;
    }
    // SAFETY: `vip_path` is a 32x32 `c_char` array, so 1024 contiguous initialized bytes inside `info`,
    // which outlives `path`.
    let path =
        unsafe { std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast::<u8>(), 1024) };
    let end = path.iter().position(|b| *b == 0)?;
    (end > 0).then(|| PathBuf::from(OsStr::from_bytes(&path[..end])))
}

fn arg_max() -> usize {
    static ARGMAX: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *ARGMAX.get_or_init(|| {
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let mut value = 0 as c_int;
        let mut len = std::mem::size_of_val(&value);
        // SAFETY: `mib` holds the 2 ints passed and `value` is writable for `len` bytes.
        let result = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                2,
                (&raw mut value).cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == 0 && value > 0 {
            value as usize
        } else {
            1 << 20
        }
    })
}

/// Run `read` over the raw `KERN_PROCARGS2` buffer: argc, exec path, padding, argv, environment.
/// The buffer is reused per thread; it is `ARG_MAX` of lazily zeroed pages, so only
/// the pages the kernel fills become resident.
fn with_procargs<T>(pid: i32, read: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    thread_local!(static BUF: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) });
    BUF.with_borrow_mut(|buf| {
        if buf.is_empty() {
            *buf = vec![0u8; arg_max()];
        }
        let mut len = buf.len();
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        // SAFETY: `mib` holds the 3 ints passed and `buf` is writable for `len` bytes, its full length.
        let result = unsafe {
            libc::sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if result != 0 {
            return None;
        }
        read(&buf[..len])
    })
}

/// Split a `KERN_PROCARGS2` buffer into argv and the NUL-terminated environment.
///
/// The kernel pads the exec path with NULs, which cannot be told apart from an
/// empty `argv[0]`; an empty first argument is read as padding and the rest shifts.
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
    let used = rest
        .iter()
        .rposition(|b| *b != 0)
        .map_or(0, |last| last + 2);
    Some((args, &rest[..used.min(rest.len())]))
}

pub fn cmdline(pid: i32) -> Option<Vec<String>> {
    with_procargs(pid, |buf| Some(split_procargs(buf)?.0))
}

pub fn environ(pid: i32) -> Option<Vec<u8>> {
    with_procargs(pid, |buf| Some(split_procargs(buf)?.1.to_vec()))
}

pub(in crate::sys) fn read_boot_id() -> io::Result<String> {
    let mut buf = [0u8; 64];
    let mut len = buf.len();
    // SAFETY: the name is a NUL-terminated literal and `buf` is writable for `len` bytes, its full length.
    let result = unsafe {
        libc::sysctlbyname(
            c"kern.bootsessionuuid".as_ptr(),
            buf.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if result != 0 {
        return Err(io::Error::last_os_error());
    }
    let text = CStr::from_bytes_until_nul(&buf[..len]).map_err(io::Error::other)?;
    Ok(text.to_string_lossy().into_owned())
}

fn c_string(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars
        .iter()
        .take_while(|c| **c != 0)
        .map(|c| *c as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn hostname() -> String {
    let mut buf = [0 as c_char; 256];
    // SAFETY: `buf` is writable for `buf.len()` bytes; a missing terminator is forced below.
    if unsafe { libc::gethostname(buf.as_mut_ptr(), buf.len()) } != 0 {
        return String::new();
    }
    buf[buf.len() - 1] = 0;
    c_string(&buf)
}

pub fn tty_path(tty: i32) -> Option<PathBuf> {
    if tty == 0 {
        return None;
    }
    let mut buf = [0 as c_char; 64];
    // SAFETY: `buf` is writable for the length passed, and `c_string` stops at its end if no NUL is written.
    let name = unsafe {
        devname_r(
            tty as libc::dev_t,
            libc::S_IFCHR,
            buf.as_mut_ptr(),
            buf.len() as c_int,
        )
    };
    if name.is_null() {
        return None;
    }
    let name = c_string(&buf);
    // devname answers "#C<major>,<minor>" for a device with no node
    let path = PathBuf::from("/dev").join(&name);
    (!name.is_empty() && !name.starts_with('#') && path.exists()).then_some(path)
}

/// Lower the calling thread to the utility QoS class. `PRIO_DARWIN_BG` throttles
/// disk I/O so hard that importing a large log takes minutes, so it is not used.
pub fn lower_thread_priority() {
    // SAFETY: takes only integers and changes only the calling thread.
    let failed = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
    if failed != 0 {
        eprintln!(
            "switchboard: history writer priority unchanged: {}",
            io::Error::from_raw_os_error(failed)
        );
    }
}

/// Directory for runtime files when `XDG_RUNTIME_DIR` is unset; `/var/folders` gets swept, this does not.
pub fn runtime_base() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Caches"))
}

const PROC_PIDFDSOCKETINFO: c_int = 3;
/// `sizeof(struct socket_fdinfo)`; libc has no binding, so the record is read by offset.
const SOCKET_FDINFO_SIZE: usize = 792;
const OFFSET_SOCKET_OPTIONS: usize = 24 + 164;
const OFFSET_SOCKET_KIND: usize = 24 + 232;
const OFFSET_TCP_STATE: usize = 24 + 240 + 80;
const OFFSET_UNIX_PATH: usize = 24 + 240 + 16 + 2;
const UNIX_PATH_LEN: usize = 104;
const SOCKINFO_TCP: i32 = 2;
const SOCKINFO_UN: i32 = 3;
const TSI_S_LISTEN: i32 = 1;
const _: () = assert!(
    OFFSET_UNIX_PATH + UNIX_PATH_LEN <= SOCKET_FDINFO_SIZE
        && OFFSET_TCP_STATE + 4 <= SOCKET_FDINFO_SIZE
);

fn socket_listens(info: &[u8]) -> bool {
    if info.len() < SOCKET_FDINFO_SIZE {
        return false;
    }
    match field::<i32>(info, OFFSET_SOCKET_KIND) {
        SOCKINFO_TCP => field::<i32>(info, OFFSET_TCP_STATE) == TSI_S_LISTEN,
        SOCKINFO_UN => {
            let accepting =
                field::<i16>(info, OFFSET_SOCKET_OPTIONS) as c_int & libc::SO_ACCEPTCONN != 0;
            accepting && info[OFFSET_UNIX_PATH] != 0
        }
        _ => false,
    }
}

fn fd_list(pid: i32) -> Vec<libc::proc_fdinfo> {
    let entry = std::mem::size_of::<libc::proc_fdinfo>();
    // SAFETY: a null buffer with size 0 only asks for the size needed.
    let needed =
        unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if needed <= 0 {
        return Vec::new();
    }
    let capacity = needed as usize / entry + 16;
    let mut fds = Vec::<libc::proc_fdinfo>::with_capacity(capacity);
    // SAFETY: `fds` has room for `capacity * entry` bytes, the size passed.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDLISTFDS,
            0,
            fds.as_mut_ptr().cast::<c_void>(),
            (capacity * entry) as c_int,
        )
    };
    if read <= 0 {
        return Vec::new();
    }
    // SAFETY: the kernel initialized `read` bytes, a whole number of entries within the capacity.
    unsafe { fds.set_len((read as usize / entry).min(capacity)) };
    fds
}

fn holds_listener(pid: i32) -> bool {
    let mut info = [0u8; SOCKET_FDINFO_SIZE];
    fd_list(pid)
        .iter()
        .filter(|fd| fd.proc_fdtype == libc::PROX_FDTYPE_SOCKET as u32)
        .any(|fd| {
            // SAFETY: `info` is writable for its full length, the size passed.
            let read = unsafe {
                libc::proc_pidfdinfo(
                    pid,
                    fd.proc_fd,
                    PROC_PIDFDSOCKETINFO,
                    info.as_mut_ptr().cast::<c_void>(),
                    info.len() as c_int,
                )
            };
            read as usize == SOCKET_FDINFO_SIZE && socket_listens(&info)
        })
}

pub fn listening(pids: &[i32]) -> std::collections::HashSet<i32> {
    pids.iter()
        .copied()
        .filter(|pid| holds_listener(*pid))
        .collect()
}

pub fn started_ms(starttime: u64) -> Option<i64> {
    i64::try_from(starttime / 1000).ok()
}

/// Watch a process for exit with a kqueue `EVFILT_PROC`/`NOTE_EXIT`; the returned
/// fd is readable once it has exited. None when the process is gone or no longer
/// has `starttime`.
pub fn watch_exit(pid: i32, starttime: u64) -> Option<ExitWatch> {
    // SAFETY: kqueue takes no arguments; failure is -1, checked below.
    let kq = unsafe { libc::kqueue() };
    if kq < 0 {
        return None;
    }
    // SAFETY: `kq` is a fresh fd from kqueue, checked non-negative, and nothing else owns it.
    let kq = unsafe { OwnedFd::from_raw_fd(kq) };
    let change = libc::kevent {
        ident: pid as libc::uintptr_t,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: `change` is one valid kevent read during the call; the event list is empty and the timeout null.
    let registered = unsafe {
        libc::kevent(
            kq.as_raw_fd(),
            &change,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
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

#[cfg(test)]
mod tests {
    use super::*;

    fn record(status: i8, tdev: i32, comm: &[u8]) -> Vec<u8> {
        let mut record = vec![0u8; KINFO_PROC_SIZE];
        record[OFFSET_STARTTIME_SEC..][..8].copy_from_slice(&1_700_000_000i64.to_ne_bytes());
        record[OFFSET_STARTTIME_USEC..][..4].copy_from_slice(&250_000i32.to_ne_bytes());
        record[OFFSET_STATUS] = status as u8;
        record[OFFSET_PID..][..4].copy_from_slice(&4242i32.to_ne_bytes());
        record[OFFSET_PPID..][..4].copy_from_slice(&7i32.to_ne_bytes());
        record[OFFSET_TDEV..][..4].copy_from_slice(&tdev.to_ne_bytes());
        record[OFFSET_COMM..][..comm.len()].copy_from_slice(comm);
        record
    }

    #[test]
    fn should_read_every_field_when_the_record_is_a_sleeping_process() {
        let stat = parse_record(&record(libc::SSLEEP as i8, 0x1000003, b"claude")).unwrap();
        assert_eq!((stat.pid, stat.ppid, stat.tty), (4242, 7, 0x1000003));
        assert_eq!(stat.starttime, 1_700_000_000_250_000);
        assert_eq!(
            (stat.state, stat.comm.as_str()),
            (ProcState::Sleeping, "claude")
        );
    }

    #[test]
    fn should_skip_the_record_when_the_process_is_still_being_created() {
        assert!(parse_record(&record(libc::SIDL as i8, 0, b"new")).is_none());
    }

    #[test]
    fn should_report_no_tty_when_the_device_is_nodev() {
        assert_eq!(
            parse_record(&record(libc::SRUN as i8, NODEV, b"daemon"))
                .unwrap()
                .tty,
            0
        );
    }

    #[test]
    fn should_report_a_zombie_when_the_status_is_szomb() {
        assert_eq!(
            parse_record(&record(libc::SZOMB as i8, 0, b"dead"))
                .unwrap()
                .state,
            ProcState::Zombie
        );
    }

    #[test]
    fn should_keep_all_sixteen_comm_bytes_when_the_name_is_unterminated() {
        let stat = parse_record(&record(libc::SRUN as i8, 0, b"0123456789abcdefg")).unwrap();
        assert_eq!(stat.comm, "0123456789abcdefg");
    }

    #[test]
    fn should_split_argv_and_environ_when_the_buffer_is_procargs2() {
        let mut buf = 2i32.to_ne_bytes().to_vec();
        buf.extend(b"/bin/claude\0\0\0claude\0--resume\0A=1\0B=\0\0\0");
        let (args, env) = split_procargs(&buf).unwrap();
        assert_eq!(args, ["claude", "--resume"]);
        assert_eq!(env, b"A=1\0B=\0");
    }

    fn socket(kind: i32, tcp_state: i32, options: i16, path: &[u8]) -> Vec<u8> {
        let mut info = vec![0u8; SOCKET_FDINFO_SIZE];
        info[OFFSET_SOCKET_KIND..][..4].copy_from_slice(&kind.to_ne_bytes());
        info[OFFSET_TCP_STATE..][..4].copy_from_slice(&tcp_state.to_ne_bytes());
        info[OFFSET_SOCKET_OPTIONS..][..2].copy_from_slice(&options.to_ne_bytes());
        info[OFFSET_UNIX_PATH..][..path.len()].copy_from_slice(path);
        info
    }

    #[test]
    fn should_report_a_listener_when_the_tcp_state_is_listen() {
        assert!(socket_listens(&socket(SOCKINFO_TCP, TSI_S_LISTEN, 0, b"")));
    }

    #[test]
    fn should_not_report_a_listener_when_the_tcp_state_is_established() {
        assert!(!socket_listens(&socket(
            SOCKINFO_TCP,
            4,
            libc::SO_ACCEPTCONN as i16,
            b""
        )));
    }

    #[test]
    fn should_report_a_listener_when_a_unix_socket_accepts_on_a_path() {
        assert!(socket_listens(&socket(
            SOCKINFO_UN,
            0,
            libc::SO_ACCEPTCONN as i16,
            b"/x/s.sock"
        )));
    }

    #[test]
    fn should_not_report_a_listener_when_a_unix_socket_has_no_path_or_does_not_accept() {
        assert!(!socket_listens(&socket(
            SOCKINFO_UN,
            0,
            libc::SO_ACCEPTCONN as i16,
            b""
        )));
        assert!(!socket_listens(&socket(SOCKINFO_UN, 0, 0, b"/x/s.sock")));
    }

    #[test]
    fn should_not_report_a_listener_when_the_record_is_short_or_another_kind() {
        assert!(!socket_listens(&[0u8; 10]));
        assert!(!socket_listens(&socket(
            0,
            TSI_S_LISTEN,
            libc::SO_ACCEPTCONN as i16,
            b"/x"
        )));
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
