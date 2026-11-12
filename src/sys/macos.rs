use super::{Hooks, ProcState, Stat};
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
    fn AXIsProcessTrustedWithOptions(options: CfRef) -> u8;
    fn AXUIElementCreateApplication(pid: i32) -> CfRef;
    fn AXUIElementCreateSystemWide() -> CfRef;
    fn AXUIElementCopyAttributeValue(element: CfRef, attribute: CfRef, value: *mut CfRef) -> i32;
    fn AXUIElementSetAttributeValue(element: CfRef, attribute: CfRef, value: CfRef) -> i32;
    fn AXUIElementPerformAction(element: CfRef, action: CfRef) -> i32;
    fn AXUIElementSetMessagingTimeout(element: CfRef, seconds: f32) -> i32;
    static kAXTrustedCheckOptionPrompt: CfRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFArrayGetCount(array: CfRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CfRef, index: isize) -> CfRef;
    fn CFDictionaryGetValue(dict: CfRef, key: CfRef) -> CfRef;
    fn CFNumberGetValue(number: CfRef, kind: isize, out: *mut c_void) -> u8;
    fn CFRelease(object: CfRef);
    fn CFGetTypeID(object: CfRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: CfRef) -> u8;
    fn CFStringGetLength(string: CfRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(string: CfRef, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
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
const OFFSET_UID: usize = 420;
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

/// Effective uid of a live process (`kp_eproc.e_ucred.cr_uid`).
pub fn uid(pid: i32) -> Option<u32> {
    let records = kinfo_procs(libc::KERN_PROC_PID, pid).ok()?;
    let record = records.as_chunks::<KINFO_PROC_SIZE>().0.iter().find(|r| field::<i32>(r.as_slice(), OFFSET_PID) == pid)?;
    Some(field::<u32>(record.as_slice(), OFFSET_UID))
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

/// How long one Accessibility request waits on an app before giving up, so a hung
/// terminal cannot stall dispatch.
const AX_TIMEOUT_SECONDS: f32 = 0.25;
const AX_API_DISABLED: i32 = -25211;

/// A Core Foundation object this code owns, released on drop.
struct Owned(CfRef);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the reference came from a Create or Copy call and is released once.
            unsafe { CFRelease(self.0) };
        }
    }
}

fn cf_string(text: &str) -> Owned {
    // SAFETY: the bytes are valid for the call; the string is copied.
    Owned(unsafe { CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as isize, UTF8, 0) })
}

/// Whether this process holds the Accessibility grant. With `prompt`, macOS shows its
/// "would like to control this computer" dialog once when it does not.
pub fn ax_trusted(prompt: bool) -> bool {
    if !prompt {
        // SAFETY: a null options dictionary asks without prompting.
        return unsafe { AXIsProcessTrustedWithOptions(std::ptr::null()) } != 0;
    }
    // SAFETY: the dictionary holds two static CF objects and is released after the call.
    unsafe {
        let keys = [kAXTrustedCheckOptionPrompt];
        let values = [kCFBooleanTrue];
        let options = Owned(CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        ));
        AXIsProcessTrustedWithOptions(options.0) != 0
    }
}

/// The application's Accessibility element. The first call sets the request timeout
/// on the system-wide element, which is the default for every element of the process,
/// so one hung terminal cannot stall dispatch.
fn ax_application(pid: i32) -> io::Result<Owned> {
    static TIMEOUT: std::sync::Once = std::sync::Once::new();
    TIMEOUT.call_once(|| {
        // SAFETY: Create rule; `Owned` releases it.
        let system = Owned(unsafe { AXUIElementCreateSystemWide() });
        unsafe { AXUIElementSetMessagingTimeout(system.0, AX_TIMEOUT_SECONDS) };
    });
    // SAFETY: Create rule; `Owned` releases it.
    let app = Owned(unsafe { AXUIElementCreateApplication(pid) });
    if app.0.is_null() {
        return Err(io::Error::other(format!("no accessibility element for pid {pid}")));
    }
    Ok(app)
}

/// Copy rule: the caller owns the value. Err carries the AXError.
fn ax_attribute(element: CfRef, name: &str) -> Result<Owned, i32> {
    let name = cf_string(name);
    let mut value = std::ptr::null();
    // SAFETY: `element` is live for the call and `value` receives an owned reference on success.
    let status = unsafe { AXUIElementCopyAttributeValue(element, name.0, &mut value) };
    match (status, value.is_null()) {
        (0, false) => Ok(Owned(value)),
        (0, true) => Err(-1),
        (status, _) => Err(status),
    }
}

fn ax_string(element: CfRef, name: &str) -> Option<String> {
    let value = ax_attribute(element, name).ok()?;
    // SAFETY: the type is checked before the string calls; the buffer is the size asked for.
    unsafe {
        if CFGetTypeID(value.0) != CFStringGetTypeID() {
            return None;
        }
        let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(value.0), UTF8) + 1;
        let mut buf = vec![0u8; size as usize];
        if CFStringGetCString(value.0, buf.as_mut_ptr().cast(), size, UTF8) == 0 {
            return None;
        }
        Some(CStr::from_bytes_until_nul(&buf).ok()?.to_string_lossy().into_owned())
    }
}

fn ax_bool(element: CfRef, name: &str) -> bool {
    let Ok(value) = ax_attribute(element, name) else {
        return false;
    };
    // SAFETY: the type is checked before the boolean read.
    unsafe { CFGetTypeID(value.0) == CFBooleanGetTypeID() && CFBooleanGetValue(value.0) != 0 }
}

fn ax_error(attribute: &str, status: i32) -> io::Error {
    match status {
        AX_API_DISABLED => io::Error::new(io::ErrorKind::PermissionDenied, "Accessibility not granted"),
        status => io::Error::other(format!("{attribute} status {status}")),
    }
}

fn ax_windows_of(app: &Owned) -> io::Result<Owned> {
    ax_attribute(app.0, "AXWindows").map_err(|status| ax_error("AXWindows", status))
}

/// Windows of an application, minimized ones included, in front-to-back order, then
/// the marked windows of its Window menu that Accessibility does not list (other Spaces).
/// `focused` and `main` are read only when `front`: they cost two requests a window
/// and only matter for the front-most app. Without the Accessibility grant the
/// error is `PermissionDenied`.
pub fn ax_windows(pid: i32, front: bool) -> io::Result<Vec<super::AxWindow>> {
    let app = ax_application(pid)?;
    let list = ax_windows_of(&app)?;
    // SAFETY: elements are borrowed from `list`, which outlives the loop.
    let count = unsafe { CFArrayGetCount(list.0) };
    let mut windows: Vec<super::AxWindow> = (0..count)
        .map(|i| unsafe { CFArrayGetValueAtIndex(list.0, i) })
        .map(|window| super::AxWindow {
            title: ax_string(window, "AXTitle").unwrap_or_default(),
            focused: front && ax_bool(window, "AXFocused"),
            main: front && ax_bool(window, "AXMain"),
        })
        .collect();
    // Windows on other Spaces are missing from AXWindows but listed in the Window menu.
    let menu = ax_menu_window_titles(pid).unwrap_or_default();
    windows.extend(super::other_space_windows(&windows, menu));
    Ok(windows)
}

/// Title of the window that has the keyboard in `pid`: its focused window, else its
/// main window. Two requests, for polling the front-most app.
pub fn ax_focused_title(pid: i32) -> io::Result<Option<String>> {
    let app = ax_application(pid)?;
    let window = match ax_attribute(app.0, "AXFocusedWindow") {
        Ok(window) => window,
        Err(AX_API_DISABLED) => return Err(ax_error("AXFocusedWindow", AX_API_DISABLED)),
        Err(_) => match ax_attribute(app.0, "AXMainWindow") {
            Ok(window) => window,
            Err(AX_API_DISABLED) => return Err(ax_error("AXMainWindow", AX_API_DISABLED)),
            Err(_) => return Ok(None),
        },
    };
    Ok(ax_string(window.0, "AXTitle"))
}

/// Whether a window title ends with the marker, ignoring trailing whitespace.
fn title_has_marker(title: &str, marker: &str) -> bool {
    title.trim_end().ends_with(marker)
}

/// Bring the window whose title ends with `title_suffix` to the front of its app:
/// restore it when minimized, raise it, and make it the main window. The caller
/// activates the app first.
pub fn ax_raise(pid: i32, title_suffix: &str) -> io::Result<()> {
    let app = ax_application(pid)?;
    let list = ax_windows_of(&app)?;
    // SAFETY: elements are borrowed from `list`, which outlives the loop.
    let windows = (0..unsafe { CFArrayGetCount(list.0) }).map(|i| unsafe { CFArrayGetValueAtIndex(list.0, i) });
    for window in windows {
        if !ax_string(window, "AXTitle").is_some_and(|title| title_has_marker(&title, title_suffix)) {
            continue;
        }
        // SAFETY: `window` is live; the attribute and action names are owned for the calls.
        unsafe {
            if ax_bool(window, "AXMinimized") {
                AXUIElementSetAttributeValue(window, cf_string("AXMinimized").0, kCFBooleanFalse);
            }
            let status = AXUIElementPerformAction(window, cf_string("AXRaise").0);
            if status != 0 {
                return Err(io::Error::other(format!("AXRaise status {status}")));
            }
            AXUIElementSetAttributeValue(window, cf_string("AXMain").0, kCFBooleanTrue);
        }
        return Ok(());
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("no window of pid {pid} titled ...{title_suffix}")))
}

/// Children of an Accessibility element, as owned array.
fn ax_children(element: CfRef) -> Option<Owned> {
    ax_attribute(element, "AXChildren").ok()
}

fn array_items(array: &Owned) -> impl Iterator<Item = CfRef> + '_ {
    // SAFETY: items are borrowed from `array`, which outlives the iterator.
    (0..unsafe { CFArrayGetCount(array.0) }).map(|i| unsafe { CFArrayGetValueAtIndex(array.0, i) })
}

/// How many menu-bar menus are searched for the window list, from the right. The
/// window list lives in the Window menu, which sits just before Help in every Cocoa
/// app; searching from the right finds it without knowing the localized name.
const WINDOW_MENU_SEARCH: usize = 3;

/// Walk the window list of the app's Window menu: `visit` sees each entry and its
/// title, and returns `Some` to stop. Accessibility lists only the current Space's
/// windows, but the Window menu holds every window on every Space.
fn with_window_menu<T>(pid: i32, mut visit: impl FnMut(CfRef, &str) -> Option<T>) -> io::Result<Option<T>> {
    let app = ax_application(pid)?;
    let bar = ax_attribute(app.0, "AXMenuBar").map_err(|status| ax_error("AXMenuBar", status))?;
    let Some(bar_children) = ax_children(bar.0) else {
        return Ok(None);
    };
    let items: Vec<CfRef> = array_items(&bar_children).collect();
    for item in items.iter().rev().take(WINDOW_MENU_SEARCH) {
        let Some(menus) = ax_children(*item) else {
            continue;
        };
        for menu in array_items(&menus) {
            let Some(entries) = ax_children(menu) else {
                continue;
            };
            for entry in array_items(&entries) {
                let Some(title) = ax_string(entry, "AXTitle") else {
                    continue;
                };
                if let Some(found) = visit(entry, &title) {
                    return Ok(Some(found));
                }
            }
        }
    }
    Ok(None)
}

/// Titles in the app's Window menu that end with a `[sbw:..]` marker: its windows on
/// every Space.
fn ax_menu_window_titles(pid: i32) -> io::Result<Vec<String>> {
    let mut titles = Vec::new();
    with_window_menu(pid, |_, title| {
        if title.trim_end().ends_with(']') && title.contains("[sbw:") {
            titles.push(title.to_owned());
        }
        None::<()>
    })?;
    Ok(titles)
}

/// Bring a window forward through the app's Window menu, which switches to the window's
/// Space when it is on another one. The caller activates the app afterwards.
pub fn ax_press_menu_window(pid: i32, title_suffix: &str) -> io::Result<()> {
    let pressed = with_window_menu(pid, |entry, title| {
        if !title_has_marker(title, title_suffix) {
            return None;
        }
        // SAFETY: `entry` is live for the call; the action name is owned for it.
        Some(unsafe { AXUIElementPerformAction(entry, cf_string("AXPress").0) })
    })?;
    match pressed {
        Some(0) => Ok(()),
        Some(status) => Err(io::Error::other(format!("AXPress status {status}"))),
        None => Err(io::Error::new(io::ErrorKind::NotFound, format!("no Window menu entry of pid {pid} titled ...{title_suffix}"))),
    }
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

/// Register `(carbon modifiers, keycode)` pairs, calling `on_press(index)` on each
/// press once an AppKit event loop runs. Needs no permission, but the process must
/// be in the GUI session. Pairs that fail to register are logged and skipped; the
/// result is how many registered.
fn install_hotkeys(who: &str, keys: &[(u32, u32)], on_press: impl Fn(usize) + 'static) -> io::Result<usize> {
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
            Err(error) => eprintln!("{who}: binding {} not registered: {error}", index + 1),
        }
    }
    eprintln!("{who}: {registered} of {} hotkeys registered", keys.len());
    Ok(registered)
}

type Id = *mut c_void;

/// Call an Objective-C method: `send!(Return; receiver, "selector:", arg => Type, ...)`.
/// The caller vouches that the types are the selector's real signature.
macro_rules! send {
    ($ret:ty; $recv:expr, $sel:literal $(, $arg:expr => $t:ty)*) => {{
        let call: extern "C" fn(Id, Id $(, $t)*) -> $ret =
            std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
        call($recv, sel_registerName(concat!($sel, "\0").as_ptr().cast()) $(, $arg)*)
    }};
}

unsafe fn class(name: &CStr) -> Id {
    unsafe { objc_getClass(name.as_ptr()) }
}

unsafe fn shared_application() -> Id {
    unsafe { send!(Id; class(c"NSApplication"), "sharedApplication") }
}

/// Register `(carbon modifiers, keycode)` pairs and run AppKit's event loop on
/// the calling thread, which must be the main thread, calling `on_press(index)`
/// on each press. None registering is an error.
pub fn run_hotkeys(keys: &[(u32, u32)], on_press: impl Fn(usize) + 'static) -> io::Result<()> {
    if install_hotkeys("switchboard keys", keys, on_press)? == 0 {
        return Err(io::Error::other("no hotkey registered"));
    }
    // SAFETY: the receiver is the NSApplication singleton.
    unsafe {
        let app = shared_application();
        send!(i8; app, "setActivationPolicy:", ACTIVATION_POLICY_PROHIBITED => isize);
        send!((); app, "run");
    }
    Ok(())
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Size {
    width: f64,
    height: f64,
}

#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontCreateUIFontForLanguage(kind: u32, size: f64, language: CfRef) -> CfRef;
    fn CTLineCreateWithAttributedString(text: CfRef) -> CfRef;
    fn CTLineGetTypographicBounds(line: CfRef, ascent: *mut f64, descent: *mut f64, leading: *mut f64) -> f64;
    fn CTLineDraw(line: CfRef, context: CfRef);
    static kCTFontAttributeName: CfRef;
    static kCTForegroundColorFromContextAttributeName: CfRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFDataCreate(allocator: CfRef, bytes: *const u8, length: isize) -> CfRef;
    fn CFStringCreateWithBytes(allocator: CfRef, bytes: *const u8, length: isize, encoding: u32, external: u8) -> CfRef;
    fn CFAttributedStringCreate(allocator: CfRef, text: CfRef, attributes: CfRef) -> CfRef;
    fn CFDictionaryCreate(
        allocator: CfRef,
        keys: *const CfRef,
        values: *const CfRef,
        count: isize,
        key_callbacks: *const u8,
        value_callbacks: *const u8,
    ) -> CfRef;
    fn CFAbsoluteTimeGetCurrent() -> f64;
    fn CFRunLoopGetMain() -> CfRef;
    fn CFRunLoopAddTimer(run_loop: CfRef, timer: CfRef, mode: CfRef);
    fn CFRunLoopTimerCreate(
        allocator: CfRef,
        fire: f64,
        interval: f64,
        flags: u64,
        order: isize,
        callout: extern "C" fn(CfRef, *mut c_void),
        context: *mut c_void,
    ) -> CfRef;
    static kCFBooleanTrue: CfRef;
    static kCFBooleanFalse: CfRef;
    static kCFRunLoopCommonModes: CfRef;
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGColorSpaceCreateWithName(name: CfRef) -> CfRef;
    fn CGColorSpaceRelease(space: CfRef);
    fn CGDataProviderCreateWithCFData(data: CfRef) -> CfRef;
    fn CGDataProviderRelease(provider: CfRef);
    fn CGImageCreate(
        width: usize,
        height: usize,
        bits_per_component: usize,
        bits_per_pixel: usize,
        bytes_per_row: usize,
        space: CfRef,
        bitmap_info: u32,
        provider: CfRef,
        decode: *const f64,
        interpolate: u8,
        intent: i32,
    ) -> CfRef;
    fn CGImageRelease(image: CfRef);
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: CfRef,
        bitmap_info: u32,
    ) -> CfRef;
    fn CGContextScaleCTM(context: CfRef, sx: f64, sy: f64);
    fn CGContextSetRGBFillColor(context: CfRef, r: f64, g: f64, b: f64, a: f64);
    fn CGContextSetTextPosition(context: CfRef, x: f64, y: f64);
    fn CGContextRelease(context: CfRef);
    #[cfg(test)]
    fn CGSessionCopyCurrentDictionary() -> CfRef;
    static kCGColorSpaceSRGB: CfRef;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    fn objc_registerClassPair(class: Id);
    fn class_addMethod(class: Id, selector: Id, imp: *const c_void, types: *const c_char) -> u8;
}

const UTF8: u32 = 0x0800_0100;
const FONT_SYSTEM: u32 = 2;
/// `kCGImageAlphaPremultipliedLast` with the default byte order: R, G, B, A in memory.
const PREMULTIPLIED_LAST: u32 = 1;
const ACTIVATION_POLICY_ACCESSORY: isize = 1;
const VARIABLE_LENGTH: f64 = -1.;
const LEFT_MOUSE_UP_MASK: u64 = 1 << 2;
const RIGHT_MOUSE_UP_MASK: u64 = 1 << 4;
const RIGHT_MOUSE_DOWN: usize = 3;
const RIGHT_MOUSE_UP: usize = 4;
const CONTROL_KEY: usize = 1 << 18;
/// Space on each side of the image inside the status button.
const BUTTON_PAD: f64 = 4.;
const REFRESH_SECONDS: f64 = 0.25;

/// A CTLine of `text` in the chip font, drawn in the context's fill color.
unsafe fn text_line(text: &str) -> CfRef {
    unsafe {
        let font = CTFontCreateUIFontForLanguage(FONT_SYSTEM, crate::board::CHIP_FONT, std::ptr::null());
        let keys = [kCTFontAttributeName, kCTForegroundColorFromContextAttributeName];
        let values = [font, kCFBooleanTrue];
        let attributes = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            2,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        let string = CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), text.len() as isize, UTF8, 0);
        let attributed = CFAttributedStringCreate(std::ptr::null(), string, attributes);
        let line = CTLineCreateWithAttributedString(attributed);
        for object in [font, attributes, string, attributed] {
            CFRelease(object);
        }
        line
    }
}

/// Width in points of `text` in the chip font.
pub fn text_width(text: &str) -> f64 {
    // SAFETY: the line is created and released here.
    unsafe {
        let line = text_line(text);
        let width = CTLineGetTypographicBounds(line, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
        CFRelease(line);
        width
    }
}

/// Draw the labels over the image, vertically centered, with CoreText.
fn draw_labels(image: &mut crate::board::Image, labels: &[crate::board::Label], scale: f64) {
    if labels.is_empty() {
        return;
    }
    // SAFETY: the context draws into `image.rgba` and is released before it is used again.
    unsafe {
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let context = CGBitmapContextCreate(
            image.rgba.as_mut_ptr().cast(),
            image.width,
            image.height,
            8,
            image.width * 4,
            space,
            PREMULTIPLIED_LAST,
        );
        CGColorSpaceRelease(space);
        if context.is_null() {
            return;
        }
        CGContextScaleCTM(context, scale, scale);
        let height = image.height as f64 / scale;
        for label in labels {
            let line = text_line(&label.text);
            let (mut ascent, mut descent) = (0., 0.);
            CTLineGetTypographicBounds(line, &mut ascent, &mut descent, std::ptr::null_mut());
            let [r, g, b, a] = label.color.map(|c| f64::from(c) / 255.);
            CGContextSetRGBFillColor(context, r, g, b, a);
            CGContextSetTextPosition(context, label.x, (height - ascent - descent) / 2. + descent);
            CTLineDraw(line, context);
            CFRelease(line);
        }
        CGContextRelease(context);
    }
}

/// An owned NSImage of `image`, `scale` pixels per point; null when it is empty.
unsafe fn ns_image(image: &crate::board::Image, scale: f64) -> Id {
    if image.width == 0 || image.height == 0 {
        return std::ptr::null_mut();
    }
    unsafe {
        let data = CFDataCreate(std::ptr::null(), image.rgba.as_ptr(), image.rgba.len() as isize);
        let provider = CGDataProviderCreateWithCFData(data);
        CFRelease(data);
        let space = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
        let picture = CGImageCreate(
            image.width,
            image.height,
            8,
            32,
            image.width * 4,
            space,
            PREMULTIPLIED_LAST,
            provider,
            std::ptr::null(),
            0,
            0,
        );
        CGColorSpaceRelease(space);
        CGDataProviderRelease(provider);
        if picture.is_null() {
            return std::ptr::null_mut();
        }
        let size = Size {
            width: image.width as f64 / scale,
            height: image.height as f64 / scale,
        };
        let allocated = send!(Id; class(c"NSImage"), "alloc");
        let made = send!(Id; allocated, "initWithCGImage:size:", picture => CfRef, size => Size);
        CGImageRelease(picture);
        made
    }
}

unsafe fn ns_string(text: &str) -> Id {
    let text = std::ffi::CString::new(text.replace('\0', "")).unwrap_or_default();
    unsafe { send!(Id; class(c"NSString"), "stringWithUTF8String:", text.as_ptr() => *const c_char) }
}

unsafe fn release(object: Id) {
    unsafe { send!((); object, "release") }
}

/// Run `body` inside an autorelease pool.
fn with_pool<T>(body: impl FnOnce() -> T) -> T {
    // SAFETY: a pool is created and drained around the body.
    unsafe {
        let pool = send!(Id; send!(Id; class(c"NSAutoreleasePool"), "alloc"), "init");
        let out = body();
        send!((); pool, "drain");
        out
    }
}

/// Open `url` with the default application.
pub fn open_url(url: &str) -> io::Result<()> {
    with_pool(|| {
        // SAFETY: plain AppKit calls on the main thread.
        let opened = unsafe {
            let url = send!(Id; class(c"NSURL"), "URLWithString:", ns_string(url) => Id);
            if url.is_null() {
                return Err(io::Error::other("not a URL"));
            }
            let workspace = send!(Id; class(c"NSWorkspace"), "sharedWorkspace");
            send!(i8; workspace, "openURL:", url => Id)
        };
        match opened {
            0 => Err(io::Error::other("no application opened the URL")),
            _ => Ok(()),
        }
    })
}

/// Everything the status item callbacks reach; touched only on the main thread.
struct Ui {
    poll: Box<dyn FnMut() -> Option<crate::board::Frame>>,
    act: std::rc::Rc<dyn Fn(crate::board::Action)>,
    /// Set while the menu is on screen; the item keeps its length then.
    menu_open: bool,
    item: Id,
    button: Id,
    target: Id,
    frame: Option<crate::board::Frame>,
    /// The actions of the menu on screen, by item tag.
    menu: Vec<Option<crate::board::Action>>,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

fn with_ui<T>(body: impl FnOnce(&mut Ui) -> T) -> Option<T> {
    UI.with_borrow_mut(|ui| ui.as_mut().map(body))
}

/// Poll for a new frame and put it on the status item. State is read and written
/// inside `with_ui`; AppKit is called outside it, since a call can re-enter a callback.
fn refresh() {
    with_pool(|| {
        let Some((item, button, mut frame, menu_open)) =
            with_ui(|ui| Some((ui.item, ui.button, (ui.poll)()?, ui.menu_open))).flatten()
        else {
            return;
        };
        draw_labels(&mut frame.image, &frame.labels, frame.scale);
        // SAFETY: AppKit calls on the main thread with objects `run_ui` retained.
        unsafe {
            let image = ns_image(&frame.image, frame.scale);
            if !image.is_null() {
                send!((); button, "setImage:", image => Id);
                release(image);
            }
            if !menu_open {
                let length = frame.width_points() + 2. * BUTTON_PAD;
                send!((); item, "setLength:", length => f64);
            }
            send!((); button, "setToolTip:", ns_string(&frame.tooltip) => Id);
        }
        with_ui(|ui| ui.frame = Some(frame));
    });
}

fn act(action: crate::board::Action) {
    if let Some(act) = with_ui(|ui| ui.act.clone()) {
        act(action);
    }
    refresh();
}

extern "C" fn refresh_fired(_timer: CfRef, _info: *mut c_void) {
    refresh();
}

extern "C" fn status_clicked(_this: Id, _selector: Id, button: Id) {
    with_pool(|| {
        // SAFETY: AppKit calls on the main thread; the event is the one being delivered.
        let (menu_wanted, x) = unsafe {
            let event = send!(Id; shared_application(), "currentEvent");
            if event.is_null() {
                return;
            }
            let kind = send!(usize; event, "type");
            let flags = send!(usize; event, "modifierFlags");
            // The event delivered to a status item action carries no usable location, so
            // convert the pointer from screen to button coordinates. Only 16-byte
            // `Point`s cross `objc_msgSend`; a `Rect` return needs `_stret` on x86_64.
            let pointer = send!(Point; class(c"NSEvent"), "mouseLocation");
            let window = send!(Id; button, "window");
            let in_window = send!(Point; window, "convertPointFromScreen:", pointer => Point);
            let in_button = send!(Point; button, "convertPoint:fromView:", in_window => Point, std::ptr::null_mut() => Id);
            (
                matches!(kind, RIGHT_MOUSE_DOWN | RIGHT_MOUSE_UP) || flags & CONTROL_KEY != 0,
                in_button.x - BUTTON_PAD,
            )
        };
        let target = with_ui(|ui| {
            let frame = ui.frame.as_ref()?;
            let index = crate::board::hit(&frame.segments, x)?;
            frame.targets.get(index).cloned()
        })
        .flatten();
        match target {
            Some(selector) if !menu_wanted => act(crate::board::Action::Focus(selector)),
            _ => show_menu(),
        }
    });
}

extern "C" fn menu_chosen(_this: Id, _selector: Id, sender: Id) {
    // SAFETY: `sender` is the NSMenuItem that was chosen.
    let tag = unsafe { send!(isize; sender, "tag") };
    let chosen = with_ui(|ui| usize::try_from(tag).ok().and_then(|tag| ui.menu.get(tag).cloned()))
        .flatten()
        .flatten();
    if let Some(action) = chosen {
        act(action);
    }
}

/// Pop up the menu from the status item; returns when it closes.
fn show_menu() {
    let Some((entries, item, button, target)) = with_ui(|ui| {
        Some((ui.frame.as_ref()?.menu.clone(), ui.item, ui.button, ui.target))
    })
    .flatten() else {
        return;
    };
    // SAFETY: AppKit calls on the main thread; every object made here is released.
    unsafe {
        let menu = send!(Id; send!(Id; class(c"NSMenu"), "alloc"), "init");
        send!((); menu, "setAutoenablesItems:", 0 => i8);
        let mut actions = Vec::new();
        for (tag, entry) in entries.iter().enumerate() {
            match entry {
                crate::board::Entry::Separator => {
                    send!((); menu, "addItem:", send!(Id; class(c"NSMenuItem"), "separatorItem") => Id);
                    actions.push(None);
                }
                crate::board::Entry::Item(entry) => {
                    let made = send!(Id; class(c"NSMenuItem"), "alloc");
                    let chosen = sel_registerName(c"menuChosen:".as_ptr());
                    let made = send!(Id; made, "initWithTitle:action:keyEquivalent:",
                        ns_string(&entry.title) => Id, chosen => Id, ns_string("") => Id);
                    send!((); made, "setTag:", tag as isize => isize);
                    send!((); made, "setTarget:", target => Id);
                    send!((); made, "setEnabled:", entry.action.is_some() as i8 => i8);
                    send!((); made, "setState:", entry.checked as isize => isize);
                    if let Some(style) = entry.dot {
                        let dot = ns_image(&crate::board::dot(style, crate::board::SCALE), crate::board::SCALE);
                        if !dot.is_null() {
                            send!((); made, "setImage:", dot => Id);
                            release(dot);
                        }
                    }
                    send!((); menu, "addItem:", made => Id);
                    release(made);
                    actions.push(entry.action.clone());
                }
            }
        }
        with_ui(|ui| ui.menu = actions);
        // A status item shows its menu when clicked; the action does not run while one is set.
        send!((); item, "setMenu:", menu => Id);
        with_ui(|ui| ui.menu_open = true);
        send!((); button, "performClick:", std::ptr::null_mut() => Id);
        with_ui(|ui| ui.menu_open = false);
        send!((); item, "setMenu:", std::ptr::null_mut() => Id);
        release(menu);
    }
}

/// The Objective-C class that receives clicks and menu choices, made once.
unsafe fn make_target() -> io::Result<Id> {
    unsafe {
        let name = c"SwitchboardBoardTarget";
        let mut class = objc_getClass(name.as_ptr());
        if class.is_null() {
            class = objc_allocateClassPair(self::class(c"NSObject"), name.as_ptr(), 0);
            if class.is_null() {
                return Err(io::Error::other("cannot create the click target class"));
            }
            let clicked: extern "C" fn(Id, Id, Id) = status_clicked;
            let chosen: extern "C" fn(Id, Id, Id) = menu_chosen;
            class_addMethod(class, sel_registerName(c"statusClicked:".as_ptr()), clicked as *const c_void, c"v@:@".as_ptr());
            class_addMethod(class, sel_registerName(c"menuChosen:".as_ptr()), chosen as *const c_void, c"v@:@".as_ptr());
            objc_registerClassPair(class);
        }
        Ok(send!(Id; send!(Id; class, "alloc"), "init"))
    }
}

/// Put the board in the menu bar, register the hotkeys, and run AppKit's event
/// loop on the calling thread, which must be the main thread. Hotkeys that do not
/// register are logged; the board runs anyway.
pub fn run_ui(hotkeys: &[(u32, u32)], on_press: impl Fn(usize) + 'static, hooks: Hooks) -> io::Result<()> {
    let Hooks { poll, act } = hooks;
    if !hotkeys.is_empty() {
        match install_hotkeys("switchboard ui", hotkeys, on_press) {
            Ok(0) => eprintln!("switchboard ui: no hotkey registered; another process may hold them"),
            Ok(_) => {}
            Err(error) => eprintln!("switchboard ui: hotkeys: {error}"),
        }
    }
    // SAFETY: AppKit calls on the main thread; the retained objects live for the process.
    unsafe {
        let app = shared_application();
        send!(i8; app, "setActivationPolicy:", ACTIVATION_POLICY_ACCESSORY => isize);
        let target = make_target()?;
        let bar = send!(Id; class(c"NSStatusBar"), "systemStatusBar");
        let item = send!(Id; bar, "statusItemWithLength:", VARIABLE_LENGTH => f64);
        let button = if item.is_null() { item } else { send!(Id; item, "button") };
        if button.is_null() {
            return Err(io::Error::other("no menu bar status item; is there a GUI session?"));
        }
        send!(Id; item, "retain");
        send!((); button, "setTarget:", target => Id);
        send!((); button, "setAction:", sel_registerName(c"statusClicked:".as_ptr()) => Id);
        send!(isize; button, "sendActionOn:", LEFT_MOUSE_UP_MASK | RIGHT_MOUSE_UP_MASK => u64);
        UI.set(Some(Ui {
            poll,
            act: act.into(),
            menu_open: false,
            item,
            button,
            target,
            frame: None,
            menu: Vec::new(),
        }));
        refresh();
        let timer = CFRunLoopTimerCreate(
            std::ptr::null(),
            CFAbsoluteTimeGetCurrent() + REFRESH_SECONDS,
            REFRESH_SECONDS,
            0,
            0,
            refresh_fired,
            std::ptr::null_mut(),
        );
        CFRunLoopAddTimer(CFRunLoopGetMain(), timer, kCFRunLoopCommonModes);
        send!((); app, "run");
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
    fn should_list_windows_or_refuse_when_asking_about_our_own_process() {
        // Fine either way: a session with no grant refuses, one with it answers.
        match ax_windows(std::process::id() as i32, true) {
            Ok(_) => assert!(ax_trusted(false)),
            Err(error) => assert!(!ax_trusted(false) || error.kind() != io::ErrorKind::PermissionDenied),
        }
    }

    #[test]
    fn should_match_the_marker_when_the_title_ends_with_it_and_trailing_whitespace() {
        assert!(title_has_marker("sleep [sbw:1:2]", "[sbw:1:2]"));
        assert!(title_has_marker("sleep [sbw:1:2] \t ", "[sbw:1:2]"));
        assert!(!title_has_marker("[sbw:1:2] sleep", "[sbw:1:2]"));
        assert!(!title_has_marker("[sbw:1:22]", "[sbw:1:2]"));
    }

    #[test]
    fn should_not_find_a_window_when_no_title_matches() {
        if !ax_trusted(false) {
            return;
        }
        let error = ax_raise(std::process::id() as i32, "[sbw:no:such]").unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::PermissionDenied);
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

    #[test]
    fn should_measure_text_when_drawing_chips() {
        let (short, long) = (text_width("ab"), text_width("abcdefghij"));
        assert!(short > 0. && long > short * 3., "{short} {long}");
        assert_eq!(text_width(""), 0.);
    }

    #[test]
    fn should_draw_labels_over_the_shapes_when_chips_have_text() {
        let mut model_frame = crate::board::render(
            &crate::board::Model {
                up: true,
                sessions: vec![crate::board::Session {
                    selector: "s".into(),
                    label: "mm".into(),
                    short: "mm".into(),
                    status: "idle".into(),
                    focused: false,
                    dim: false,
                    tooltip: String::new(),
                }],
            },
            crate::board::Mode::Chips,
            crate::board::SCALE,
            &text_width,
        );
        let plain = model_frame.image.clone();
        draw_labels(&mut model_frame.image, &model_frame.labels, model_frame.scale);
        assert_ne!(model_frame.image, plain);
        // the corner stays transparent
        assert_eq!(model_frame.image.pixel(0, 0), [0, 0, 0, 0]);
    }

    #[test]
    fn should_make_a_status_image_when_in_gui_session() {
        // SAFETY: only asks whether a window server session exists.
        let session = unsafe { CGSessionCopyCurrentDictionary() };
        if std::env::var_os("SSH_CONNECTION").is_some() || session.is_null() {
            return;
        }
        let frame = crate::board::render(
            &crate::board::Model { up: false, sessions: vec![] },
            crate::board::Mode::Circles,
            crate::board::SCALE,
            &text_width,
        );
        // SAFETY: AppKit objects made and released here; the image is thread-safe to create.
        unsafe {
            let image = ns_image(&frame.image, frame.scale);
            assert!(!image.is_null());
            let size = send!(Size; image, "size");
            assert_eq!(size.height, 18.);
            release(image);
        }
    }
}
