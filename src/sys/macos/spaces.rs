//! Desktop (Space) numbers and window positions. Space numbers come from the private
//! CGS calls Mission Control uses, which macOS does not document; every answer is
//! optional, so a change in a macOS release costs only the ordering, never a crash.

use super::cf::{self, CfRef, Owned};
use std::collections::HashMap;

#[link(name = "CoreGraphics", kind = "framework")]
// SAFETY: the CGS calls match the signatures yabai and AltTab use; the public calls and
// statics match the CoreGraphics headers.
unsafe extern "C" {
    fn CGSMainConnectionID() -> i32;
    fn CGSCopyManagedDisplaySpaces(connection: i32) -> CfRef;
    fn CGSCopySpacesForWindows(connection: i32, mask: i32, windows: CfRef) -> CfRef;
    fn CGWindowListCreateDescriptionFromArray(windows: CfRef) -> CfRef;
    static kCGWindowNumber: CfRef;
    static kCGWindowBounds: CfRef;
}

/// `kCGSSpaceCurrent | kCGSSpaceOther | kCGSSpaceAll`: a window's Spaces, shown or not.
const ALL_SPACES: i32 = 0x7;

/// Where a window is: its desktop number, counted from 1 across displays in Mission
/// Control's order, and its top-left corner in global points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowPlace {
    pub desktop: i64,
    pub at: (i64, i64),
}

/// Desktop numbers by Space id, in the order Mission Control shows them.
fn desktop_numbers(connection: i32) -> HashMap<i64, i64> {
    // SAFETY: Copy rule; `Owned` releases the list.
    let displays = Owned(unsafe { CGSCopyManagedDisplaySpaces(connection) });
    if displays.0.is_null() {
        return HashMap::new();
    }
    let ids = cf::items(&displays)
        .filter_map(|display| cf::array_value(display, "Spaces"))
        .flat_map(|spaces| {
            cf::items(&spaces)
                .filter_map(|space| {
                    let id = cf::value(space, cf::string("id64").0);
                    let id = if id.is_null() {
                        cf::value(space, cf::string("ManagedSpaceID").0)
                    } else {
                        id
                    };
                    cf::to_i64(id)
                })
                .collect::<Vec<_>>()
        });
    numbered(ids)
}

/// Number ids from 1 in the order given, keeping the first number of a repeated id.
fn numbered(ids: impl IntoIterator<Item = i64>) -> HashMap<i64, i64> {
    let mut numbers = HashMap::new();
    for id in ids {
        let next = numbers.len() as i64 + 1;
        numbers.entry(id).or_insert(next);
    }
    numbers
}

/// The lowest desktop number of the Spaces a window is on; a window on every Space
/// counts as on the first.
fn window_desktop(connection: i32, window: u32, numbers: &HashMap<i64, i64>) -> Option<i64> {
    let id = cf::number(i64::from(window));
    let windows = cf::array(&[id.0]);
    // SAFETY: Copy rule; `Owned` releases the list.
    let spaces = Owned(unsafe { CGSCopySpacesForWindows(connection, ALL_SPACES, windows.0) });
    if spaces.0.is_null() {
        return None;
    }
    cf::items(&spaces)
        .filter_map(|space| numbers.get(&cf::to_i64(space)?).copied())
        .min()
}

/// Top-left corners of the windows that still exist, by window id.
fn window_origins(windows: &[u32]) -> HashMap<u32, (i64, i64)> {
    let ids = cf::raw_u32_array(windows);
    // SAFETY: Copy rule; `Owned` releases the list.
    let list = Owned(unsafe { CGWindowListCreateDescriptionFromArray(ids.0) });
    if list.0.is_null() {
        return HashMap::new();
    }
    cf::items(&list)
        .filter_map(|window| {
            // SAFETY: the keys are framework constants, never written after load.
            let (number_key, bounds_key) = unsafe { (kCGWindowNumber, kCGWindowBounds) };
            let id = u32::try_from(cf::to_i64(cf::value(window, number_key))?).ok()?;
            let bounds = cf::value(window, bounds_key);
            let x = cf::to_f64(cf::value(bounds, cf::string("X").0))?;
            let y = cf::to_f64(cf::value(bounds, cf::string("Y").0))?;
            Some((id, (x.round() as i64, y.round() as i64)))
        })
        .collect()
}

/// Where each still-open window is; windows that are closed or on no numbered Space
/// are left out.
pub fn window_places(windows: &[u32]) -> HashMap<u32, WindowPlace> {
    if windows.is_empty() {
        return HashMap::new();
    }
    // SAFETY: returns this process's window-server connection, made on first use.
    let connection = unsafe { CGSMainConnectionID() };
    let numbers = desktop_numbers(connection);
    let origins = window_origins(windows);
    origins
        .into_iter()
        .filter_map(|(window, at)| {
            let desktop = window_desktop(connection, window, &numbers)?;
            Some((window, WindowPlace { desktop, at }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_number_spaces_from_one_in_order_when_ids_are_listed() {
        let numbers = numbered([40, 7, 99]);
        assert_eq!(numbers[&40], 1);
        assert_eq!(numbers[&7], 2);
        assert_eq!(numbers[&99], 3);
    }

    #[test]
    fn should_keep_the_first_number_when_a_space_id_repeats() {
        let numbers = numbered([5, 6, 5, 8]);
        assert_eq!(numbers[&5], 1);
        assert_eq!(numbers[&6], 2);
        assert_eq!(numbers[&8], 3);
        assert!(numbered([]).is_empty());
    }

    #[test]
    fn should_answer_nothing_when_no_windows_are_asked_about() {
        assert!(window_places(&[]).is_empty());
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    // SAFETY: matches the CoreGraphics header.
    unsafe extern "C" {
        fn CGWindowListCopyWindowInfo(options: u32, window: u32) -> CfRef;
    }

    #[test]
    fn should_place_on_screen_windows_on_a_numbered_desktop_when_in_a_gui_session() {
        // `kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements`.
        // SAFETY: Copy rule; `Owned` releases the list.
        let list = Owned(unsafe { CGWindowListCopyWindowInfo(1 | 16, 0) });
        if list.0.is_null() || std::env::var_os("SSH_CONNECTION").is_some() {
            return;
        }
        // SAFETY: the key is a framework constant.
        let key = unsafe { kCGWindowNumber };
        let ids: Vec<u32> = cf::items(&list)
            .filter_map(|w| u32::try_from(cf::to_i64(cf::value(w, key))?).ok())
            .collect();
        if ids.is_empty() {
            return;
        }
        let places = window_places(&ids);
        assert!(!places.is_empty(), "no on-screen window got a desktop");
        assert!(places.values().all(|p| p.desktop >= 1), "{places:?}");
    }

    #[test]
    fn should_leave_out_windows_that_do_not_exist() {
        // Window ids are small counters; this one is far past any a session reaches.
        assert!(window_places(&[u32::MAX - 1]).is_empty());
    }
}
