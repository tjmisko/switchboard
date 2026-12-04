use std::time::{Duration, Instant};
use switchboard::nav::{Confirmations, Pending};

#[test]
fn should_confirm_only_the_dispatch_that_was_verified() {
    let mut confirmations = Confirmations::default();
    let now = Instant::now();
    let earlier = now - Duration::from_millis(100);
    confirmations.begin(Pending::new("pid:5".into(), 5, 10, now), None, now);
    assert!(!confirmations.confirm_verified(earlier, now));
    assert!(confirmations.deadline().is_some());
    assert!(confirmations.confirm_verified(now, now + Duration::from_millis(40)));
    assert!(confirmations.deadline().is_none());
    assert!(!confirmations.confirm_verified(now, now));
}

#[test]
fn should_count_a_failure_when_no_pane_level_check_confirms_in_time() {
    let mut confirmations = Confirmations::default();
    let now = Instant::now();
    confirmations.begin(Pending::new("pid:5".into(), 5, 10, now), None, now);
    assert!(confirmations.expire(now + Duration::from_secs(5)).is_some());
    assert_eq!(confirmations.failures, 1);
}

#[test]
fn should_ignore_a_late_success_when_a_newer_focus_is_pending() {
    let mut confirmations = Confirmations::default();
    let first = Instant::now();
    let second = first + Duration::from_millis(30);
    confirmations.begin(Pending::new("pid:5".into(), 5, 10, first), None, first);
    confirmations.begin(Pending::new("pid:6".into(), 6, 10, second), None, second);
    assert_eq!(confirmations.superseded, 1);
    assert!(!confirmations.confirm_verified(first, second));
    assert!(confirmations.fail_verified(first).is_none());
    assert_eq!(confirmations.failures, 0);
    assert!(confirmations.deadline().is_some());
    assert!(confirmations.confirm_verified(second, second + Duration::from_millis(5)));
}

#[test]
fn should_count_a_failure_when_the_check_reports_the_focus_did_not_land() {
    let mut confirmations = Confirmations::default();
    let now = Instant::now();
    confirmations.begin(Pending::new("pid:5".into(), 5, 10, now), None, now);
    let failed = confirmations
        .fail_verified(now)
        .expect("the pending focus fails");
    assert_eq!(failed.pid, 5);
    assert_eq!(confirmations.failures, 1);
    assert!(confirmations.deadline().is_none());
    assert!(confirmations.fail_verified(now).is_none());
    assert_eq!(confirmations.failures, 1);
}
