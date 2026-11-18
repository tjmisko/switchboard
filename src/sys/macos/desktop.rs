//! Which application is in front, and bringing one forward.

use super::cf::{self, CfRef};
use std::io;

#[link(name = "ApplicationServices", kind = "framework")]
// SAFETY: these match the Process Manager headers; `[u32; 2]` has the layout of `ProcessSerialNumber`.
unsafe extern "C" {
    fn GetProcessForPID(pid: i32, psn: *mut [u32; 2]) -> i32;
    fn SetFrontProcessWithOptions(psn: *const [u32; 2], options: u32) -> i32;
}

#[link(name = "CoreGraphics", kind = "framework")]
// SAFETY: these match the CoreGraphics headers; the statics are constants the framework sets before main.
unsafe extern "C" {
    fn CGWindowListCopyWindowInfo(options: u32, window: u32) -> CfRef;
    static kCGWindowLayer: CfRef;
    static kCGWindowOwnerPID: CfRef;
}

/// `kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements`.
const WINDOWS_ON_SCREEN_WITHOUT_DESKTOP: u32 = 1 | 16;
const SET_FRONT_PROCESS_FRONT_WINDOW_ONLY: u32 = 1;
const SET_FRONT_PROCESS_CAUSED_BY_USER: u32 = 1 << 1;

/// Owner of the front-most normal window. An application with no window on screen
/// is never reported as front-most, so a windowless Finder reads as the app below it.
/// `NSWorkspace.frontmostApplication` goes stale in a process with no run loop; the
/// window list is always current and needs no permission for owner pids.
pub fn frontmost_pid() -> Option<i32> {
    // SAFETY: Copy rule; `Owned` releases the list, and the keys are CF statics.
    let list = cf::Owned(unsafe { CGWindowListCopyWindowInfo(WINDOWS_ON_SCREEN_WITHOUT_DESKTOP, 0) });
    if list.0.is_null() {
        return None;
    }
    let pid = cf::items(&list).find_map(|window| {
        // SAFETY: `kCGWindowLayer` is a framework constant, never written after load.
        if window.is_null() || cf::int_value(window, unsafe { kCGWindowLayer }) != Some(0) {
            return None;
        }
        // SAFETY: `kCGWindowOwnerPID` is a framework constant, never written after load.
        cf::int_value(window, unsafe { kCGWindowOwnerPID })
    });
    pid.filter(|pid| *pid > 0)
}

/// Raise an application above the others. `NSRunningApplication.activate` stalls
/// about a second on any thread but the main one, which a tokio daemon cannot lend;
/// these deprecated process-manager calls take under a millisecond from any thread.
pub fn activate_app(pid: i32) -> io::Result<()> {
    let mut psn = [0u32; 2];
    // SAFETY: plain calls; `psn` is filled by the first and read by the second.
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
