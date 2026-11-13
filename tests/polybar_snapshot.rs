use switchboard::feed;
use serde_json::json;

#[test]
fn should_produce_the_same_polybar_line_as_before_for_the_fixture_feed() {
    let view = serde_json::from_str(include_str!("fixtures/polybar/feed.json")).unwrap();
    let line = feed::polybar(&view, &json!({}));
    assert_eq!(line, include_str!("fixtures/polybar/line.txt").trim_end_matches('\n'));
}
