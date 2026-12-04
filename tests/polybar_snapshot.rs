use switchboard::present::{self, Feed, Projects};

#[test]
fn should_produce_the_same_polybar_line_as_before_for_the_fixture_feed() {
    let view = serde_json::from_str(include_str!("fixtures/polybar/feed.json")).unwrap();
    let cells = present::cells(&Feed::from_json(&view), &Projects::default(), 0);
    let line = switchboard::bar::format::polybar::line(&cells);
    assert_eq!(
        line,
        include_str!("fixtures/polybar/line.txt").trim_end_matches('\n')
    );
}
