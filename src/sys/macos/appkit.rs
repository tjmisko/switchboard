//! Objective-C dispatch and the AppKit calls the hotkey and board run loops share.
//! Three runtime functions stand in for an objc crate: a selector is sent through
//! `objc_msgSend` transmuted to the method's real signature.

use std::ffi::{CStr, c_char, c_void};
use std::io;

pub(crate) type Id = *mut c_void;

#[link(name = "AppKit", kind = "framework")]
#[link(name = "objc")]
// SAFETY: these match <objc/runtime.h> and <objc/message.h>; `objc_msgSend` is only called through `send!`,
// transmuted to the method's real signature.
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    pub(crate) fn sel_registerName(name: *const c_char) -> Id;
    pub(crate) fn objc_msgSend();
    pub(crate) fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra: usize) -> Id;
    pub(crate) fn objc_registerClassPair(class: Id);
    pub(crate) fn class_addMethod(
        class: Id,
        selector: Id,
        imp: *const c_void,
        types: *const c_char,
    ) -> u8;
}

/// Call an Objective-C method: `send!(Return; receiver, "selector:", arg => Type, ...)`.
/// The caller vouches that the types are the selector's real signature. Only returns
/// of at most 16 bytes may cross; a larger struct would need `objc_msgSend_stret` on x86_64.
macro_rules! send {
    ($ret:ty; $recv:expr, $sel:literal $(, $arg:expr => $t:ty)*) => {{
        let call: extern "C" fn($crate::sys::macos::appkit::Id, $crate::sys::macos::appkit::Id $(, $t)*) -> $ret =
            std::mem::transmute($crate::sys::macos::appkit::objc_msgSend as unsafe extern "C" fn());
        call(
            $recv,
            $crate::sys::macos::appkit::sel_registerName(concat!($sel, "\0").as_ptr().cast())
            $(, $arg)*
        )
    }};
}
pub(crate) use send;

/// No Dock icon and never activated: a process that only listens.
pub(crate) const ACTIVATION_POLICY_PROHIBITED: isize = 2;
/// No Dock icon, but it may own a status item.
pub(crate) const ACTIVATION_POLICY_ACCESSORY: isize = 1;

pub(crate) unsafe fn class(name: &CStr) -> Id {
    // SAFETY: `name` is a NUL-terminated C string valid for the call; an unknown class gives null.
    unsafe { objc_getClass(name.as_ptr()) }
}

pub(crate) unsafe fn shared_application() -> Id {
    // SAFETY: sharedApplication takes no arguments and returns an object; both callers run on the main thread.
    unsafe { send!(Id; class(c"NSApplication"), "sharedApplication") }
}

/// An autoreleased NSString; NULs are dropped since the C string cannot carry them.
pub(crate) unsafe fn ns_string(text: &str) -> Id {
    let text = std::ffi::CString::new(text.replace('\0', "")).unwrap_or_default();
    // SAFETY: `text` is a NUL-terminated UTF-8 C string that outlives the call, and the NSString copies it.
    unsafe {
        send!(Id; class(c"NSString"), "stringWithUTF8String:", text.as_ptr() => *const c_char)
    }
}

pub(crate) unsafe fn release(object: Id) {
    // SAFETY: every caller owns a reference to `object`, made by alloc/init, and gives it up here.
    unsafe { send!((); object, "release") }
}

/// Run `body` inside an autorelease pool.
pub(crate) fn with_pool<T>(body: impl FnOnce() -> T) -> T {
    // SAFETY: a pool is created and drained around the body.
    unsafe {
        let pool = send!(Id; send!(Id; class(c"NSAutoreleasePool"), "alloc"), "init");
        let out = body();
        send!((); pool, "drain");
        out
    }
}

/// Set the activation policy and run AppKit's event loop on the calling thread, which
/// must be the main thread. Returns when the application terminates.
pub(crate) unsafe fn run_application(policy: isize) {
    // SAFETY: both callers run on the main thread; setActivationPolicy: takes an NSInteger and returns a BOOL.
    unsafe {
        let app = shared_application();
        send!(i8; app, "setActivationPolicy:", policy => isize);
        send!((); app, "run");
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
