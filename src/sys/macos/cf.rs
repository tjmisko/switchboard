//! Core Foundation: ownership of the objects the other files create, and readers for
//! the strings, booleans and numbers they hand back.

use std::ffi::{CStr, c_char, c_void};

pub(crate) type CfRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
// SAFETY: these match the CoreFoundation headers; the statics are constants the framework sets before main.
unsafe extern "C" {
    pub(crate) fn CFRelease(object: CfRef);
    fn CFGetTypeID(object: CfRef) -> usize;
    fn CFArrayGetCount(array: CfRef) -> isize;
    fn CFArrayGetValueAtIndex(array: CfRef, index: isize) -> CfRef;
    fn CFDictionaryGetValue(dict: CfRef, key: CfRef) -> CfRef;
    fn CFDictionaryCreate(
        allocator: CfRef,
        keys: *const CfRef,
        values: *const CfRef,
        count: isize,
        key_callbacks: *const u8,
        value_callbacks: *const u8,
    ) -> CfRef;
    fn CFNumberGetValue(number: CfRef, kind: isize, out: *mut c_void) -> u8;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(boolean: CfRef) -> u8;
    fn CFStringGetTypeID() -> usize;
    fn CFStringGetLength(string: CfRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(string: CfRef, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFStringCreateWithBytes(
        allocator: CfRef,
        bytes: *const u8,
        length: isize,
        encoding: u32,
        external: u8,
    ) -> CfRef;
    pub(crate) fn CFDataCreate(allocator: CfRef, bytes: *const u8, length: isize) -> CfRef;
    pub(crate) fn CFAttributedStringCreate(
        allocator: CfRef,
        text: CfRef,
        attributes: CfRef,
    ) -> CfRef;
    pub(crate) fn CFAbsoluteTimeGetCurrent() -> f64;
    pub(crate) fn CFRunLoopGetMain() -> CfRef;
    pub(crate) fn CFRunLoopAddTimer(run_loop: CfRef, timer: CfRef, mode: CfRef);
    pub(crate) fn CFRunLoopTimerCreate(
        allocator: CfRef,
        fire: f64,
        interval: f64,
        flags: u64,
        order: isize,
        callout: extern "C" fn(CfRef, *mut c_void),
        context: *mut c_void,
    ) -> CfRef;
    pub(crate) fn CFRunLoopTimerInvalidate(timer: CfRef);
    pub(crate) static kCFBooleanTrue: CfRef;
    pub(crate) static kCFBooleanFalse: CfRef;
    pub(crate) static kCFRunLoopCommonModes: CfRef;
    // Only their addresses are passed on, so the callback structs are declared as bytes.
    static kCFTypeDictionaryKeyCallBacks: u8;
    static kCFTypeDictionaryValueCallBacks: u8;
}

pub(crate) const UTF8: u32 = 0x0800_0100;
const NUMBER_INT: isize = 9;

/// A Core Foundation object this code owns, released on drop.
pub(crate) struct Owned(pub(crate) CfRef);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the reference came from a Create or Copy call and is released once.
            unsafe { CFRelease(self.0) };
        }
    }
}

pub(crate) fn string(text: &str) -> Owned {
    // SAFETY: the bytes are valid for the call; the string is copied.
    Owned(unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            text.as_ptr(),
            text.len() as isize,
            UTF8,
            0,
        )
    })
}

/// A dictionary of CF objects, which it retains.
pub(crate) fn dictionary(keys: &[CfRef], values: &[CfRef]) -> Owned {
    assert_eq!(keys.len(), values.len());
    // SAFETY: the slices are read for the call only; the type callbacks retain the entries.
    Owned(unsafe {
        CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            keys.len() as isize,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    })
}

/// The items of an array, borrowed from it.
pub(crate) fn items(array: &Owned) -> impl Iterator<Item = CfRef> + '_ {
    // SAFETY: items are borrowed from `array`, which outlives the iterator.
    (0..unsafe { CFArrayGetCount(array.0) }).map(|i| unsafe { CFArrayGetValueAtIndex(array.0, i) })
}

/// The text of a string; None for a null or any other type.
pub(crate) fn to_string(value: CfRef) -> Option<String> {
    // SAFETY: the type is checked before the string calls; the buffer is the size asked for.
    unsafe {
        if value.is_null() || CFGetTypeID(value) != CFStringGetTypeID() {
            return None;
        }
        let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(value), UTF8) + 1;
        let mut buf = vec![0u8; size as usize];
        if CFStringGetCString(value, buf.as_mut_ptr().cast(), size, UTF8) == 0 {
            return None;
        }
        Some(
            CStr::from_bytes_until_nul(&buf)
                .ok()?
                .to_string_lossy()
                .into_owned(),
        )
    }
}

/// A boolean's value; false for a null or any other type.
pub(crate) fn to_bool(value: CfRef) -> bool {
    // SAFETY: the type is checked before the boolean read.
    unsafe {
        !value.is_null()
            && CFGetTypeID(value) == CFBooleanGetTypeID()
            && CFBooleanGetValue(value) != 0
    }
}

/// The integer under `key` in a dictionary.
pub(crate) fn int_value(dict: CfRef, key: CfRef) -> Option<i32> {
    // SAFETY: Get rule, nothing is owned; `out` is the size the int type needs.
    let value = unsafe { CFDictionaryGetValue(dict, key) };
    let mut out = 0i32;
    let read = !value.is_null()
        && unsafe { CFNumberGetValue(value, NUMBER_INT, (&raw mut out).cast()) } != 0;
    read.then_some(out)
}
