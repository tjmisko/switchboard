use std::time::{Duration, SystemTime, UNIX_EPOCH};
use switchboard::counters::{Latency, percentile, us_since_unix_ms};

#[test]
fn should_report_no_percentiles_when_no_delay_was_recorded() {
    let latency = Latency::new();
    latency.arrived(None);
    let json = latency.json();
    assert_eq!(json["changes"], 1);
    assert_eq!(json["samples"], 0);
    assert!(json["p50_us"].is_null());
    assert!(json["p95_us"].is_null());
    assert!(json["max_us"].is_null());
    assert!(json["last_at_ms"].as_u64().unwrap() > 0);
}

#[test]
fn should_report_nearest_rank_percentiles_when_delays_were_recorded() {
    let latency = Latency::new();
    for delay in (1..=100).rev() {
        latency.arrived(Some(delay * 1000));
    }
    let json = latency.json();
    assert_eq!(json["changes"], 100);
    assert_eq!(json["samples"], 100);
    assert_eq!(json["p50_us"], 50_000);
    assert_eq!(json["p95_us"], 95_000);
    assert_eq!(json["max_us"], 100_000);
}

#[test]
fn should_keep_only_recent_delays_when_many_changes_arrive() {
    let latency = Latency::new();
    for _ in 0..1000 {
        latency.arrived(Some(9_000_000));
    }
    for _ in 0..256 {
        latency.arrived(Some(1));
    }
    let json = latency.json();
    assert_eq!(json["changes"], 1256);
    assert_eq!(json["samples"], 256);
    assert_eq!(json["max_us"], 1);
}

#[test]
fn should_pick_the_only_value_when_one_sample_exists() {
    assert_eq!(percentile(&[7], 50), Some(7));
    assert_eq!(percentile(&[7], 95), Some(7));
    assert_eq!(percentile(&[7], 0), Some(7));
    assert_eq!(percentile(&[], 50), None);
}

#[test]
fn should_measure_microseconds_since_a_unix_ms_stamp_when_the_stamp_is_in_the_past() {
    let now = UNIX_EPOCH + Duration::from_millis(1_700_000_001_250);
    assert_eq!(us_since_unix_ms(1_700_000_000_250, now), Some(1_000_000));
    assert_eq!(us_since_unix_ms(1_700_000_001_250, now), Some(0));
}

#[test]
fn should_drop_the_delay_when_the_stamp_is_in_the_future() {
    let now = SystemTime::now();
    let ahead = switchboard::counters::unix_ms(now) + 5_000;
    assert_eq!(us_since_unix_ms(ahead, now), None);
}

#[test]
fn should_count_a_focus_change_when_the_user_moved_between_known_windows() {
    use switchboard::counters::user_focus_change;
    assert!(user_focus_change(&Some("pid:1"), &Some("pid:2"), false));
}

#[test]
fn should_not_count_a_focus_change_when_a_dispatch_caused_it() {
    use switchboard::counters::user_focus_change;
    assert!(!user_focus_change(&Some("pid:1"), &Some("pid:2"), true));
}

#[test]
fn should_not_count_a_focus_change_when_either_side_is_unknown() {
    use switchboard::counters::user_focus_change;
    assert!(!user_focus_change(&None, &Some("pid:2"), false));
    assert!(!user_focus_change(&Some("pid:1"), &None, false));
    assert!(!user_focus_change::<&str>(&None, &None, false));
}

#[test]
fn should_not_count_a_focus_change_when_the_window_is_the_same() {
    use switchboard::counters::user_focus_change;
    assert!(!user_focus_change(&Some("pid:1"), &Some("pid:1"), false));
}
