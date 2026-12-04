#![cfg(feature = "history")]

use std::time::Instant;
use switchboard::history::query::{self, ListQuery};

#[test]
#[ignore = "reads the live history database"]
fn should_time_list_and_session_on_the_live_database() {
    let path = switchboard::config::history_path();
    let conn = query::open_read_only(&path).unwrap();
    for round in 0..3 {
        let started = Instant::now();
        let list = query::list(
            &conn,
            &ListQuery {
                limit: Some(50),
                ..Default::default()
            },
        );
        let list_time = started.elapsed();
        assert!(!query::is_error(&list), "{list}");
        let session = list["sessions"][0]["session"].as_str().unwrap().to_string();
        let started = Instant::now();
        let stats = query::session_stats_cached(&conn, &session);
        let session_time = started.elapsed();
        assert!(!query::is_error(&stats), "{stats}");
        eprintln!(
            "round {round}: list {list_time:?}, session {session_time:?}, rows {}",
            list["sessions"].as_array().unwrap().len()
        );
    }
}
