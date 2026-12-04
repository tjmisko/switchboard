use std::{cell::RefCell, io};
use switchboard::wm::{Raised, focus_with, raise_or_press};

fn recorder() -> RefCell<Vec<String>> {
    RefCell::new(Vec::new())
}

fn log(calls: &RefCell<Vec<String>>, line: String) -> io::Result<()> {
    calls.borrow_mut().push(line);
    Ok(())
}

#[test]
fn should_activate_then_press_the_window_menu_when_accessibility_cannot_find_the_window() {
    let calls = recorder();
    let raise = |_: i32, _: &str| Err(io::Error::new(io::ErrorKind::NotFound, "other space"));
    let activate = |pid: i32| log(&calls, format!("activate {pid}"));
    let press = |pid: i32, marker: &str| log(&calls, format!("press {pid} {marker}"));
    assert_eq!(
        raise_or_press(7, "[sbw:7:14]", raise, activate, press).unwrap(),
        Raised::ThroughMenu
    );
    assert_eq!(*calls.borrow(), ["activate 7", "press 7 [sbw:7:14]"]);
}

#[test]
fn should_not_press_the_window_menu_when_the_raise_succeeds_or_fails_otherwise() {
    let calls = recorder();
    let activate = |_: i32| log(&calls, "activate".into());
    let press = |_: i32, _: &str| log(&calls, "press".into());
    assert_eq!(
        raise_or_press(7, "[sbw:7:0]", |_, _| Ok(()), activate, press).unwrap(),
        Raised::InPlace
    );
    let denied = |_: i32, _: &str| Err(io::Error::new(io::ErrorKind::PermissionDenied, "no grant"));
    assert_eq!(
        raise_or_press(7, "[sbw:7:0]", denied, activate, press)
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    assert!(calls.borrow().is_empty());
}

#[test]
fn should_report_the_press_error_when_the_window_menu_has_no_entry_either() {
    let missing = |_: i32, _: &str| Err(io::Error::new(io::ErrorKind::NotFound, "gone"));
    assert!(raise_or_press(7, "[sbw:7:9]", missing, |_| Ok(()), missing).is_err());
}

#[test]
fn should_not_activate_again_when_the_window_came_through_the_menu() {
    let calls = recorder();
    let activate = |pid: i32| log(&calls, format!("activate {pid}"));
    assert!(focus_with("ax:7:[sbw:7:14]", activate, |_, _| Ok(Raised::ThroughMenu)).is_ok());
    assert!(calls.borrow().is_empty());
    assert!(focus_with("ax:7:[sbw:7:0]", activate, |_, _| Ok(Raised::InPlace)).is_ok());
    assert_eq!(*calls.borrow(), ["activate 7"]);
}

#[test]
fn should_still_activate_when_the_menu_path_fails() {
    let calls = recorder();
    let activate = |pid: i32| log(&calls, format!("activate {pid}"));
    let failed = |_: i32, _: &str| Err(io::Error::new(io::ErrorKind::NotFound, "no entry"));
    assert!(focus_with("ax:7:[sbw:7:9]", activate, failed).is_ok());
    assert_eq!(*calls.borrow(), ["activate 7"]);
}
