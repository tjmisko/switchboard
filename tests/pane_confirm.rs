use switchboard::nav::{Confirmations, Pending};
use std::time::{Duration, Instant};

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
