//! Core Foundation: ownership of the objects the other files create, and readers for
//! the strings, booleans and numbers they hand back.

use std::ffi::{CStr, c_char, c_void};

pub(crate) type CfRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
// SAFETY: these match the CoreFoundation headers; the statics are constants the framework sets before main.
unsafe extern "C" {
    pub(crate) fn CFRelease(object: CfRef);
    fn CFRetain(object: CfRef) -> CfRef;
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
    fn CFNumberCreate(allocator: CfRef, kind: isize, value: *const c_void) -> CfRef;
    fn CFArrayCreate(
        allocator: CfRef,
        values: *const CfRef,
        count: isize,
        callbacks: *const u8,
    ) -> CfRef;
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
    static kCFTypeArrayCallBacks: u8;
}

pub(crate) const UTF8: u32 = 0x0800_0100;
const NUMBER_INT: isize = 9;
const NUMBER_SINT64: isize = 4;
const NUMBER_DOUBLE: isize = 13;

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

/// The value under `key` in a dictionary, borrowed from it; null when absent.
pub(crate) fn value(dict: CfRef, key: CfRef) -> CfRef {
    if dict.is_null() {
        return std::ptr::null();
    }
    // SAFETY: Get rule, nothing is owned.
    unsafe { CFDictionaryGetValue(dict, key) }
}

/// A number's value as a 64-bit integer; None for a null or a failed conversion.
pub(crate) fn to_i64(number: CfRef) -> Option<i64> {
    let mut out = 0i64;
    // SAFETY: `out` is the size the SInt64 type needs.
    let read = !number.is_null()
        && unsafe { CFNumberGetValue(number, NUMBER_SINT64, (&raw mut out).cast()) } != 0;
    read.then_some(out)
}

/// A number's value as a double; None for a null or a failed conversion.
pub(crate) fn to_f64(number: CfRef) -> Option<f64> {
    let mut out = 0f64;
    // SAFETY: `out` is the size the double type needs.
    let read = !number.is_null()
        && unsafe { CFNumberGetValue(number, NUMBER_DOUBLE, (&raw mut out).cast()) } != 0;
    read.then_some(out)
}

/// A number holding `value`.
pub(crate) fn number(value: i64) -> Owned {
    // SAFETY: the value is copied into the number.
    Owned(unsafe { CFNumberCreate(std::ptr::null(), NUMBER_SINT64, (&raw const value).cast()) })
}

/// An array of CF objects, which it retains.
pub(crate) fn array(values: &[CfRef]) -> Owned {
    // SAFETY: the slice is read for the call only; the type callbacks retain the entries.
    Owned(unsafe {
        CFArrayCreate(
            std::ptr::null(),
            values.as_ptr(),
            values.len() as isize,
            &raw const kCFTypeArrayCallBacks,
        )
    })
}

/// An array whose values are the raw `u32`s themselves, not CF objects, as
/// `CGWindowListCreateDescriptionFromArray` takes window ids.
pub(crate) fn raw_u32_array(values: &[u32]) -> Owned {
    let pointers: Vec<CfRef> = values.iter().map(|&v| v as usize as CfRef).collect();
    // SAFETY: null callbacks store the values as they are, without retaining them.
    Owned(unsafe {
        CFArrayCreate(
            std::ptr::null(),
            pointers.as_ptr(),
            pointers.len() as isize,
            std::ptr::null(),
        )
    })
}

/// The array under `key` in a dictionary, retained for the caller.
pub(crate) fn array_value(dict: CfRef, key: &str) -> Option<Owned> {
    let found = value(dict, string(key).0);
    if found.is_null() {
        return None;
    }
    // SAFETY: the array is borrowed from `dict`; retaining it gives `Owned` its own reference.
    unsafe { CFRetain(found) };
    Some(Owned(found))
}
