use std::{
    io,
    time::{Duration, Instant},
};
use switchboard::terminal::LastGood;

fn fail() -> io::Result<u32> {
    Err(io::Error::other("timed out"))
}

#[test]
fn should_return_fresh_result_when_call_succeeds() {
    let mut last = LastGood::new(Duration::from_secs(10));
    assert_eq!(last.take("gui", Ok(1), Instant::now()), Some(1));
}

#[test]
fn should_reuse_last_result_when_call_fails_within_ttl() {
    let mut last = LastGood::new(Duration::from_secs(10));
    let now = Instant::now();
    last.take("gui", Ok(1), now);
    assert_eq!(
        last.take("gui", fail(), now + Duration::from_secs(9)),
        Some(1)
    );
}

#[test]
fn should_drop_result_when_call_keeps_failing_past_ttl() {
    let mut last = LastGood::new(Duration::from_secs(10));
    let now = Instant::now();
    last.take("gui", Ok(1), now);
    assert_eq!(
        last.take("gui", fail(), now + Duration::from_secs(10)),
        None
    );
    assert_eq!(
        last.take("gui", fail(), now + Duration::from_secs(11)),
        None
    );
}

#[test]
fn should_return_nothing_when_call_fails_with_no_history() {
    let mut last = LastGood::new(Duration::from_secs(10));
    assert_eq!(last.take("gui", fail(), Instant::now()), None);
}

#[test]
fn should_replace_held_result_when_call_succeeds_again() {
    let mut last = LastGood::new(Duration::from_secs(10));
    let now = Instant::now();
    last.take("gui", Ok(1), now);
    last.take("gui", Ok(2), now + Duration::from_secs(1));
    assert_eq!(
        last.take("gui", fail(), now + Duration::from_secs(2)),
        Some(2)
    );
}

#[test]
fn should_keep_backends_independent_when_one_fails() {
    let mut last = LastGood::new(Duration::from_secs(10));
    let now = Instant::now();
    last.take("wezterm:1", Ok(1), now);
    last.take("wezterm:2", Ok(2), now);
    assert_eq!(last.take("wezterm:2", fail(), now), Some(2));
    assert_eq!(last.take("herdr", fail(), now), None);
    assert_eq!(last.take("wezterm:1", Ok(3), now), Some(3));
}
