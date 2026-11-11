use super::{ProcState, Stat};
use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::{CStr, OsStr, c_char, c_int, c_void};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

pub type ExitWatch = AsyncFd<OwnedFd>;

type CfRef = *const c_void;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn GetProcessForPID(pid: i32, psn: *mut [u32; 2]) -> i32;
    fn SetFrontProcessWithOptions(psn: *const [u32; 2], options: u32) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFArrayGetCount(array: CfRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CfRef, index: isize) -> CfRef;
    fn CFDictionaryGetValue(dict: CfRef, key: CfRef) -> CfRef;
    fn CFNumberGetValue(number: CfRef, kind: isize, out: *mut c_void) -> u8;
    fn CFRelease(object: CfRef);
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(options: u32, window: u32) -> CfRef;
    static kCGWindowLayer: CfRef;
    static kCGWindowOwnerPID: CfRef;
}

const CF_NUMBER_INT_TYPE: isize = 9;
const WINDOWS_ON_SCREEN_WITHOUT_DESKTOP: u32 = 1 | 16;
const SET_FRONT_PROCESS_FRONT_WINDOW_ONLY: u32 = 1;
const SET_FRONT_PROCESS_CAUSED_BY_USER: u32 = 1 << 1;

const QOS_CLASS_UTILITY: u32 = 0x11;

unsafe extern "C" {
    fn pthread_set_qos_class_self_np(class: u32, relative_priority: c_int) -> c_int;

    // The thread-safe form of devname; libc declares only the static-buffer one.
    fn devname_r(dev: libc::dev_t, mode: libc::mode_t, buf: *mut c_char, len: c_int) -> *mut c_char;
}

/// `sizeof(struct kinfo_proc)`; libc has no binding, so records are read by offset.
const KINFO_PROC_SIZE: usize = 648;
const OFFSET_STARTTIME_SEC: usize = 0;
const OFFSET_STARTTIME_USEC: usize = 8;
const OFFSET_STATUS: usize = 36;
const OFFSET_PID: usize = 40;
const OFFSET_COMM: usize = 243;
const OFFSET_PPID: usize = 560;
const OFFSET_TDEV: usize = 572;
const COMM_LEN: usize = 17;
const NODEV: i32 = -1;
const _: () = assert!(OFFSET_COMM + COMM_LEN <= OFFSET_PPID && OFFSET_TDEV + 4 <= KINFO_PROC_SIZE);

fn field<T: Copy>(record: &[u8], offset: usize) -> T {
    assert!(offset + std::mem::size_of::<T>() <= record.len());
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
        Some(buf) => (buf.as_mut_ptr().cast::<c_void>(), std::ptr::null_mut()),
        None => (std::ptr::null_mut(), std::ptr::null_mut()),
    };
    let result = unsafe { libc::sysctl(mib.as_mut_ptr(), mib.len() as u32, ptr, len, newp, 0) };
    if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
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

/// Every process of the current user, in one call.
pub fn processes() -> Vec<Stat> {
    let uid = unsafe { libc::geteuid() } as c_int;
    let Ok(records) = kinfo_procs(libc::KERN_PROC_UID, uid) else {
        return Vec::new();
    };
    records.as_chunks::<KINFO_PROC_SIZE>().0.iter().filter_map(|record| parse_record(record)).collect()
}

pub fn cwd(pid: i32) -> Option<PathBuf> {
    let mut info = unsafe { std::mem::zeroed::<libc::proc_vnodepathinfo>() };
    let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as c_int;
    let read = unsafe {
        libc::proc_pidinfo(pid, libc::PROC_PIDVNODEPATHINFO, 0, (&raw mut info).cast::<c_void>(), size)
    };
    if read != size {
        return None;
    }
    let path = unsafe { std::slice::from_raw_parts(info.pvi_cdir.vip_path.as_ptr().cast::<u8>(), 1024) };
    let end = path.iter().position(|b| *b == 0)?;
    (end > 0).then(|| PathBuf::from(OsStr::from_bytes(&path[..end])))
}

fn arg_max() -> usize {
    static ARGMAX: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *ARGMAX.get_or_init(|| {
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        let mut value = 0 as c_int;
        let mut len = std::mem::size_of_val(&value);
        let result = unsafe {
            libc::sysctl(mib.as_mut_ptr(), 2, (&raw mut value).cast(), &mut len, std::ptr::null_mut(), 0)
        };
        if result == 0 && value > 0 { value as usize } else { 1 << 20 }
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
        let result = unsafe {
            libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0)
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
    let used = rest.iter().rposition(|b| *b != 0).map_or(0, |last| last + 2);
    Some((args, &rest[..used.min(rest.len())]))
}

pub fn cmdline(pid: i32) -> Option<Vec<String>> {
    with_procargs(pid, |buf| Some(split_procargs(buf)?.0))
}

pub fn environ(pid: i32) -> Option<Vec<u8>> {
    with_procargs(pid, |buf| Some(split_procargs(buf)?.1.to_vec()))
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

fn c_string(chars: &[c_char]) -> String {
    let bytes: Vec<u8> = chars.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn hostname() -> String {
    let mut buf = [0 as c_char; 256];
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
    let name = unsafe { devname_r(tty as libc::dev_t, libc::S_IFCHR, buf.as_mut_ptr(), buf.len() as c_int) };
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
    let failed = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0) };
    if failed != 0 {
        eprintln!("switchboard: history writer priority unchanged: {}", io::Error::from_raw_os_error(failed));
    }
}

/// Directory for runtime files when `XDG_RUNTIME_DIR` is unset. `/var/folders` temp
/// files are swept after about three days without access, and connecting to a
/// socket does not refresh its access time; `~/Library/Caches` is not swept.
pub fn runtime_base() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join("Library/Caches"))
}

/// Where WezTerm keeps its `gui-sock-PID` sockets when `WEZTERM_UNIX_SOCKET` is unset.
pub fn wezterm_socket_dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share/wezterm"))
}

fn number(dict: CfRef, key: CfRef) -> Option<i32> {
    let value = unsafe { CFDictionaryGetValue(dict, key) };
    let mut out = 0i32;
    let read = !value.is_null()
        && unsafe { CFNumberGetValue(value, CF_NUMBER_INT_TYPE, (&raw mut out).cast()) } != 0;
    read.then_some(out)
}

/// Owner of the front-most normal window. An application with no window on screen
/// is never reported as front-most, so a windowless Finder reads as the app below it.
/// `NSWorkspace.frontmostApplication` goes stale in a process with no run loop; the
/// window list is always current and needs no permission for owner pids.
pub fn frontmost_pid() -> Option<i32> {
    let list = unsafe { CGWindowListCopyWindowInfo(WINDOWS_ON_SCREEN_WITHOUT_DESKTOP, 0) };
    if list.is_null() {
        return None;
    }
    let pid = (0..unsafe { CFArrayGetCount(list) }).find_map(|i| {
        let window = unsafe { CFArrayGetValueAtIndex(list, i) };
        if window.is_null() || number(window, unsafe { kCGWindowLayer }) != Some(0) {
            return None;
        }
        number(window, unsafe { kCGWindowOwnerPID })
    });
    unsafe { CFRelease(list) };
    pid.filter(|pid| *pid > 0)
}

/// Raise an application above the others. `NSRunningApplication.activate` stalls
/// about a second on any thread but the main one, which a tokio daemon cannot lend;
/// these deprecated process-manager calls take under a millisecond from any thread.
pub fn activate_app(pid: i32) -> io::Result<()> {
    let mut psn = [0u32; 2];
    let found = unsafe { GetProcessForPID(pid, &mut psn) };
    if found != 0 {
        return Err(io::Error::other(format!("no application with pid {pid} ({found})")));
    }
    let set = unsafe { SetFrontProcessWithOptions(&psn, SET_FRONT_PROCESS_FRONT_WINDOW_ONLY | SET_FRONT_PROCESS_CAUSED_BY_USER) };
    if set != 0 {
        return Err(io::Error::other(format!("activating pid {pid} failed ({set})")));
    }
    Ok(())
}

pub fn proc_root() -> Option<&'static Path> {
    None
}

pub fn socket_inodes(_pid: i32) -> HashSet<u64> {
    HashSet::new()
}

pub fn listening_unix_paths(_pid: i32) -> Vec<PathBuf> {
    Vec::new()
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
    let registered =
        unsafe { libc::kevent(kq.as_raw_fd(), &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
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

type EventTarget = *mut c_void;
type HotKeyRef = *mut c_void;

#[repr(C)]
struct EventTypeSpec {
    class: u32,
    kind: u32,
}

#[repr(C)]
#[derive(Default)]
struct HotKeyId {
    signature: u32,
    id: u32,
}

type EventHandler = extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i32;

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    fn GetApplicationEventTarget() -> EventTarget;
    fn InstallEventHandler(
        target: EventTarget,
        handler: EventHandler,
        count: usize,
        types: *const EventTypeSpec,
        context: *mut c_void,
        out: *mut *mut c_void,
    ) -> i32;
    fn RegisterEventHotKey(
        keycode: u32,
        modifiers: u32,
        id: HotKeyId,
        target: EventTarget,
        options: u32,
        out: *mut HotKeyRef,
    ) -> i32;
    #[cfg(test)]
    fn UnregisterEventHotKey(hotkey: HotKeyRef) -> i32;
    fn GetEventParameter(
        event: *mut c_void,
        name: u32,
        kind: u32,
        actual_kind: *mut u32,
        size: usize,
        actual_size: *mut usize,
        data: *mut c_void,
    ) -> i32;
}

#[link(name = "AppKit", kind = "framework")]
#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *mut c_void;
    fn sel_registerName(name: *const c_char) -> *mut c_void;
    fn objc_msgSend();
}

const KEYBOARD_CLASS: u32 = u32::from_be_bytes(*b"keyb");
const HOT_KEY_PRESSED: u32 = 5;
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const HOT_KEY_ID_TYPE: u32 = u32::from_be_bytes(*b"hkid");
const SIGNATURE: u32 = u32::from_be_bytes(*b"sbrs");
const ACTIVATION_POLICY_PROHIBITED: isize = 2;

extern "C" fn hotkey_pressed(_next: *mut c_void, event: *mut c_void, context: *mut c_void) -> i32 {
    let mut id = HotKeyId::default();
    // SAFETY: `event` is the live event Carbon passed in and `id` is the size it is told.
    let status = unsafe {
        GetEventParameter(
            event,
            DIRECT_OBJECT,
            HOT_KEY_ID_TYPE,
            std::ptr::null_mut(),
            size_of::<HotKeyId>(),
            std::ptr::null_mut(),
            (&raw mut id).cast(),
        )
    };
    if status == 0 && id.signature == SIGNATURE {
        // SAFETY: `context` is the leaked `Box<dyn Fn(usize)>` installed by `run_hotkeys`.
        let on_press = unsafe { &*context.cast::<Box<dyn Fn(usize)>>() };
        on_press(id.id as usize);
    }
    0
}

fn register_hotkey(index: usize, (modifiers, keycode): (u32, u32)) -> io::Result<HotKeyRef> {
    let id = HotKeyId {
        signature: SIGNATURE,
        id: index as u32,
    };
    let mut hotkey = std::ptr::null_mut();
    // SAFETY: plain FFI call; `hotkey` receives the reference on success.
    let status = unsafe {
        RegisterEventHotKey(keycode, modifiers, id, GetApplicationEventTarget(), 0, &mut hotkey)
    };
    match status {
        0 => Ok(hotkey),
        status => Err(io::Error::other(format!("RegisterEventHotKey status {status}"))),
    }
}

/// Register `(carbon modifiers, keycode)` pairs and run AppKit's event loop on
/// the calling thread, which must be the main thread, calling `on_press(index)`
/// on each press. Needs no permission, but the process must be in the GUI session.
/// Pairs that fail to register are logged and skipped; none registering is an error.
pub fn run_hotkeys(keys: &[(u32, u32)], on_press: impl Fn(usize) + 'static) -> io::Result<()> {
    let context: *mut Box<dyn Fn(usize)> = Box::into_raw(Box::new(Box::new(on_press)));
    let spec = EventTypeSpec {
        class: KEYBOARD_CLASS,
        kind: HOT_KEY_PRESSED,
    };
    // SAFETY: the context is leaked on purpose; the handler lives as long as the process.
    let status = unsafe {
        InstallEventHandler(
            GetApplicationEventTarget(),
            hotkey_pressed,
            1,
            &spec,
            context.cast(),
            std::ptr::null_mut(),
        )
    };
    if status != 0 {
        return Err(io::Error::other(format!("InstallEventHandler status {status}")));
    }
    let mut registered = 0;
    for (index, key) in keys.iter().enumerate() {
        match register_hotkey(index, *key) {
            Ok(_) => registered += 1,
            Err(error) => eprintln!("switchboard keys: binding {} not registered: {error}", index + 1),
        }
    }
    if registered == 0 {
        return Err(io::Error::other("no hotkey registered"));
    }
    eprintln!("switchboard keys: {registered} of {} hotkeys registered", keys.len());
    // SAFETY: objc_msgSend is cast to each selector's real signature; the
    // receivers are the NSApplication singleton and its class.
    unsafe {
        let send_id: extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let send_policy: extern "C" fn(*mut c_void, *mut c_void, isize) -> i8 =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let send_void: extern "C" fn(*mut c_void, *mut c_void) =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        let app = send_id(
            objc_getClass(c"NSApplication".as_ptr()),
            sel_registerName(c"sharedApplication".as_ptr()),
        );
        send_policy(
            app,
            sel_registerName(c"setActivationPolicy:".as_ptr()),
            ACTIVATION_POLICY_PROHIBITED,
        );
        send_void(app, sel_registerName(c"run".as_ptr()));
    }
    Ok(())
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
        assert_eq!((stat.state, stat.comm.as_str()), (ProcState::Sleeping, "claude"));
    }

    #[test]
    fn should_skip_the_record_when_the_process_is_still_being_created() {
        assert!(parse_record(&record(libc::SIDL as i8, 0, b"new")).is_none());
    }

    #[test]
    fn should_report_no_tty_when_the_device_is_nodev() {
        assert_eq!(parse_record(&record(libc::SRUN as i8, NODEV, b"daemon")).unwrap().tty, 0);
    }

    #[test]
    fn should_report_a_zombie_when_the_status_is_szomb() {
        assert_eq!(parse_record(&record(libc::SZOMB as i8, 0, b"dead")).unwrap().state, ProcState::Zombie);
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

    #[test]
    fn should_return_no_environ_when_the_buffer_ends_after_argv() {
        let mut buf = 1i32.to_ne_bytes().to_vec();
        buf.extend(b"/bin/sh\0\0sh\0");
        let (args, env) = split_procargs(&buf).unwrap();
        assert_eq!(args, ["sh"]);
        assert!(env.is_empty());
    }

    #[test]
    fn should_register_and_unregister_hotkey_when_in_gui_session() {
        if std::env::var_os("SSH_CONNECTION").is_some() {
            return;
        }
        // ctrl+alt+shift+cmd+F20, which nothing else uses
        let hotkey = register_hotkey(0, (256 | 512 | 2048 | 4096, 90)).unwrap();
        assert_eq!(unsafe { UnregisterEventHotKey(hotkey) }, 0);
    }
}
