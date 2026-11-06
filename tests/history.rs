use switchboard::{children::Closed, history};
use std::path::PathBuf;

fn db_path(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-history-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("history.sqlite")
}

fn child(session: &str, id: &str, label: &str, start: i64, end: i64) -> Closed {
    Closed {
        session: session.into(),
        id: id.into(),
        label: label.into(),
        start,
        end,
    }
}

const DAY: i64 = 86_400_000;

#[test]
fn should_keep_one_row_from_the_earliest_start_to_the_latest_end_when_a_child_is_written_twice() {
    let mut conn = history::open(&db_path("twice")).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 200)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 50, 300)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows, vec![child("s", "c", "a", 50, 300)]);
}

#[test]
fn should_keep_the_later_end_when_records_arrive_out_of_order() {
    let mut conn = history::open(&db_path("order")).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 500)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 300)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows[0].end, 500);
}

#[test]
fn should_not_shorten_a_child_when_an_older_record_arrives_after_a_longer_one() {
    let mut conn = history::open(&db_path("shorten")).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 500)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 200, 400)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!((rows[0].start, rows[0].end), (100, 500));
}

#[test]
fn should_keep_the_last_non_empty_label_when_a_later_record_has_an_empty_one() {
    let mut conn = history::open(&db_path("label")).unwrap();
    history::write(&mut conn, &[child("s", "c", "first", 100, 200)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "second", 100, 200)]).unwrap();
    history::write(&mut conn, &[child("s", "c", "", 100, 300)]).unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows[0].label, "second");
    assert_eq!(rows[0].end, 300);
}

#[test]
fn should_keep_children_separate_when_two_sessions_use_the_same_child_id() {
    let mut conn = history::open(&db_path("sessions")).unwrap();
    history::write(
        &mut conn,
        &[child("one", "c", "a", 100, 200), child("two", "c", "b", 150, 250)],
    )
    .unwrap();
    let rows = history::read(&conn, 0, 1000).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].session, "one");
    assert_eq!(rows[1].session, "two");
}

#[test]
fn should_return_a_child_that_started_days_before_the_window_but_overlaps_it() {
    let mut conn = history::open(&db_path("overlap")).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 0, 3 * DAY + 10)]).unwrap();
    let rows = history::read(&conn, 3 * DAY, 4 * DAY).unwrap();
    assert_eq!(rows.len(), 1);
}

#[test]
fn should_leave_out_a_child_that_ends_exactly_when_the_window_starts() {
    let mut conn = history::open(&db_path("edge")).unwrap();
    history::write(
        &mut conn,
        &[child("s", "before", "a", 0, 1000), child("s", "after", "a", 2000, 3000)],
    )
    .unwrap();
    assert!(history::read(&conn, 1000, 2000).unwrap().is_empty());
}

#[test]
fn should_return_no_children_and_no_error_for_a_new_database() {
    let conn = history::open(&db_path("new")).unwrap();
    assert_eq!(history::read(&conn, 0, DAY).unwrap(), vec![]);
}

#[test]
fn should_keep_existing_rows_when_reopening_an_existing_database() {
    let path = db_path("reopen");
    let mut conn = history::open(&path).unwrap();
    history::write(&mut conn, &[child("s", "c", "a", 100, 200)]).unwrap();
    drop(conn);
    let conn = history::open(&path).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 1);
    assert_eq!(history::read(&conn, 0, 1000).unwrap().len(), 1);
}
