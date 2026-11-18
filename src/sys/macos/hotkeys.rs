//! Global hotkeys through Carbon's `RegisterEventHotKey`, which needs no permission
//! but does need an AppKit event loop on the main thread to deliver presses.

use super::appkit;
use std::ffi::c_void;
use std::io;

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
// SAFETY: these match the Carbon Events headers; the `#[repr(C)]` structs mirror `EventTypeSpec` and
// `EventHotKeyID`.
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

const KEYBOARD_CLASS: u32 = u32::from_be_bytes(*b"keyb");
const HOT_KEY_PRESSED: u32 = 5;
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");
const HOT_KEY_ID_TYPE: u32 = u32::from_be_bytes(*b"hkid");
const SIGNATURE: u32 = u32::from_be_bytes(*b"sbrs");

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
        // SAFETY: `context` is the leaked `Box<dyn Fn(usize)>` installed by `install_hotkeys`.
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
pub(crate) fn install_hotkeys(who: &str, keys: &[(u32, u32)], on_press: impl Fn(usize) + 'static) -> io::Result<usize> {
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

/// Register `(carbon modifiers, keycode)` pairs and run AppKit's event loop on
/// the calling thread, which must be the main thread, calling `on_press(index)`
/// on each press. None registering is an error.
pub fn run_hotkeys(keys: &[(u32, u32)], on_press: impl Fn(usize) + 'static) -> io::Result<()> {
    if install_hotkeys("switchboard keys", keys, on_press)? == 0 {
        return Err(io::Error::other("no hotkey registered"));
    }
    // SAFETY: the main thread, which `keys::run` guarantees.
    unsafe { appkit::run_application(appkit::ACTIVATION_POLICY_PROHIBITED) };
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_register_and_unregister_hotkey_when_in_gui_session() {
        if std::env::var_os("SSH_CONNECTION").is_some() {
            return;
        }
        // ctrl+alt+shift+cmd+F20, which nothing else uses
        let hotkey = register_hotkey(0, (256 | 512 | 2048 | 4096, 90)).unwrap();
        // SAFETY: `hotkey` came from a successful RegisterEventHotKey and is unregistered once.
        assert_eq!(unsafe { UnregisterEventHotKey(hotkey) }, 0);
    }
}
