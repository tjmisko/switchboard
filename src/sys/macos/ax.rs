//! Accessibility: an application's windows and Window menu, read and raised by title
//! suffix. Needs the Accessibility grant; without it every request answers
//! `PermissionDenied`.

use super::AxWindow;
use super::cf::{self, CfRef, Owned};
use std::io;

#[link(name = "ApplicationServices", kind = "framework")]
// SAFETY: these match the Accessibility headers; the static is a constant the framework sets before main.
unsafe extern "C" {
    fn AXIsProcessTrustedWithOptions(options: CfRef) -> u8;
    fn AXUIElementCreateApplication(pid: i32) -> CfRef;
    fn AXUIElementCreateSystemWide() -> CfRef;
    fn AXUIElementCopyAttributeValue(element: CfRef, attribute: CfRef, value: *mut CfRef) -> i32;
    fn AXUIElementSetAttributeValue(element: CfRef, attribute: CfRef, value: CfRef) -> i32;
    fn AXUIElementPerformAction(element: CfRef, action: CfRef) -> i32;
    fn AXUIElementSetMessagingTimeout(element: CfRef, seconds: f32) -> i32;
    /// Private but long-standing: the window server id behind an Accessibility window.
    fn _AXUIElementGetWindow(element: CfRef, window: *mut u32) -> i32;
    static kAXTrustedCheckOptionPrompt: CfRef;
}

/// How long one Accessibility request waits on an app before giving up, so a hung
/// terminal cannot stall dispatch.
const AX_TIMEOUT_SECONDS: f32 = 0.25;
const AX_API_DISABLED: i32 = -25211;

/// Whether this process holds the Accessibility grant. With `prompt`, macOS shows its
/// "would like to control this computer" dialog once when it does not.
pub fn ax_trusted(prompt: bool) -> bool {
    if !prompt {
        // SAFETY: a null options dictionary asks without prompting.
        return unsafe { AXIsProcessTrustedWithOptions(std::ptr::null()) } != 0;
    }
    // SAFETY: the dictionary holds two CF statics and is released after the call.
    unsafe {
        let options = cf::dictionary(&[kAXTrustedCheckOptionPrompt], &[cf::kCFBooleanTrue]);
        AXIsProcessTrustedWithOptions(options.0) != 0
    }
}

/// The application's Accessibility element; the first call sets the timeout for the process.
fn ax_application(pid: i32) -> io::Result<Owned> {
    static TIMEOUT: std::sync::Once = std::sync::Once::new();
    TIMEOUT.call_once(|| {
        // SAFETY: Create rule; `Owned` releases it.
        let system = Owned(unsafe { AXUIElementCreateSystemWide() });
        // SAFETY: `system` is owned until the end of this closure and the call only reads it.
        unsafe { AXUIElementSetMessagingTimeout(system.0, AX_TIMEOUT_SECONDS) };
    });
    // SAFETY: Create rule; `Owned` releases it.
    let app = Owned(unsafe { AXUIElementCreateApplication(pid) });
    if app.0.is_null() {
        return Err(io::Error::other(format!(
            "no accessibility element for pid {pid}"
        )));
    }
    Ok(app)
}

/// Copy rule: the caller owns the value. Err carries the AXError.
fn ax_attribute(element: CfRef, name: &str) -> Result<Owned, i32> {
    let name = cf::string(name);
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
    cf::to_string(ax_attribute(element, name).ok()?.0)
}

fn ax_bool(element: CfRef, name: &str) -> bool {
    ax_attribute(element, name).is_ok_and(|value| cf::to_bool(value.0))
}

fn ax_error(attribute: &str, status: i32) -> io::Error {
    match status {
        AX_API_DISABLED => {
            io::Error::new(io::ErrorKind::PermissionDenied, "Accessibility not granted")
        }
        status => io::Error::other(format!("{attribute} status {status}")),
    }
}

fn ax_windows_of(app: &Owned) -> io::Result<Owned> {
    ax_attribute(app.0, "AXWindows").map_err(|status| ax_error("AXWindows", status))
}

/// Windows of an app on the current Space, front to back; `focused` and `main` are read only when `front`.
pub fn ax_windows(pid: i32, front: bool) -> io::Result<Vec<AxWindow>> {
    let app = ax_application(pid)?;
    let list = ax_windows_of(&app)?;
    Ok(cf::items(&list)
        .map(|window| AxWindow {
            title: ax_string(window, "AXTitle").unwrap_or_default(),
            focused: front && ax_bool(window, "AXFocused"),
            main: front && ax_bool(window, "AXMain"),
            id: ax_window_id(window),
        })
        .collect())
}

/// The window server id of an Accessibility window.
fn ax_window_id(window: CfRef) -> Option<u32> {
    let mut id = 0u32;
    // SAFETY: `window` is live for the call and `id` receives the number.
    let status = unsafe { _AXUIElementGetWindow(window, &mut id) };
    (status == 0 && id != 0).then_some(id)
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
    for window in cf::items(&list) {
        if !ax_string(window, "AXTitle").is_some_and(|title| title_has_marker(&title, title_suffix))
        {
            continue;
        }
        // SAFETY: `window` is live; the attribute and action names are owned for the calls.
        unsafe {
            if ax_bool(window, "AXMinimized") {
                AXUIElementSetAttributeValue(
                    window,
                    cf::string("AXMinimized").0,
                    cf::kCFBooleanFalse,
                );
            }
            let status = AXUIElementPerformAction(window, cf::string("AXRaise").0);
            if status != 0 {
                return Err(io::Error::other(format!("AXRaise status {status}")));
            }
            AXUIElementSetAttributeValue(window, cf::string("AXMain").0, cf::kCFBooleanTrue);
        }
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("no window of pid {pid} titled ...{title_suffix}"),
    ))
}

/// Children of an Accessibility element, as owned array.
fn ax_children(element: CfRef) -> Option<Owned> {
    ax_attribute(element, "AXChildren").ok()
}

/// Menus searched from the right for the Window menu, which sits before Help.
const WINDOW_MENU_SEARCH: usize = 3;

/// Walk the window list of the app's Window menu: `visit` sees each entry and its
/// title, and returns `Some` to stop. Accessibility lists only the current Space's
/// windows, but the Window menu holds every window on every Space.
fn with_window_menu<T>(
    pid: i32,
    mut visit: impl FnMut(CfRef, &str) -> Option<T>,
) -> io::Result<Option<T>> {
    let app = ax_application(pid)?;
    let bar = ax_attribute(app.0, "AXMenuBar").map_err(|status| ax_error("AXMenuBar", status))?;
    let Some(bar_children) = ax_children(bar.0) else {
        return Ok(None);
    };
    let items: Vec<CfRef> = cf::items(&bar_children).collect();
    for item in items.iter().rev().take(WINDOW_MENU_SEARCH) {
        let Some(menus) = ax_children(*item) else {
            continue;
        };
        for menu in cf::items(&menus) {
            let Some(entries) = ax_children(menu) else {
                continue;
            };
            for entry in cf::items(&entries) {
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

/// Titles in the app's Window menu, its own commands included.
pub fn ax_menu_window_titles(pid: i32) -> io::Result<Vec<String>> {
    let mut titles = Vec::new();
    with_window_menu(pid, |_, title| {
        titles.push(title.to_owned());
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
        Some(unsafe { AXUIElementPerformAction(entry, cf::string("AXPress").0) })
    })?;
    match pressed {
        Some(0) => Ok(()),
        Some(status) => Err(io::Error::other(format!("AXPress status {status}"))),
        None => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no Window menu entry of pid {pid} titled ...{title_suffix}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_list_windows_or_refuse_when_asking_about_our_own_process() {
        // Fine either way: a session with no grant refuses, one with it answers.
        match ax_windows(std::process::id() as i32, true) {
            Ok(_) => assert!(ax_trusted(false)),
            Err(error) => {
                assert!(!ax_trusted(false) || error.kind() != io::ErrorKind::PermissionDenied)
            }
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
}
