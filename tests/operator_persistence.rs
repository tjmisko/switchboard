#![cfg(feature = "attention")]
mod common;

use rusqlite::Connection;
use std::path::PathBuf;
use switchboard::{
    federation::RemoteKey,
    history::{
        Edge, open,
        operator::{
            Report, ctx_parse, ctx_text, read, rebuild, replay, who_parse, who_text, write,
        },
        write_settled,
    },
    model::{
        agents::AgentKey,
        events::{Focus, WindowContext},
        operator::{Ctx, OperatorRow, OperatorRules, RULES, Reason, Who},
    },
    settled::Settled,
};

const DAY: i64 = 86_400_000;
const D1: i64 = 1_799_971_200_000;
const D2: i64 = D1 + DAY;
const D3: i64 = D2 + DAY;
const SEC: i64 = 1_000;

fn db(name: &str) -> Connection {
    open(&common::temp(name).join("history.sqlite")).unwrap()
}

fn local(pid: i32) -> Who {
    Who::Local(AgentKey::from_parts(pid, 5, 7))
}

fn remote() -> Who {
    Who::Remote(RemoteKey {
        host: "h1".into(),
        boot: "0123456789abcdef0123456789abcdef".into(),
        pid: 4,
        starttime: 8,
    })
}

fn project(path: &str) -> Ctx {
    Ctx::Project(PathBuf::from(path))
}

fn window(at: i64, pid: i32, path: Option<&str>) -> (i64, Edge) {
    (
        at,
        Edge::Window(WindowContext {
            app: "foot".into(),
            pid,
            project: path.map(PathBuf::from),
        }),
    )
}

fn edges(conn: &mut Connection, edges: Vec<(i64, Edge)>) {
    write_settled(
        conn,
        &Settled {
            attention_edges: edges,
            ..Settled::default()
        },
    )
    .unwrap();
}

fn count(conn: &Connection, table: &str, rules: &str) -> i64 {
    conn.query_row(
        &format!("SELECT count(*) FROM {table} WHERE rules {rules}"),
        [],
        |row| row.get(0),
    )
    .unwrap()
}

fn all_rows() -> Vec<OperatorRow> {
    vec![
        OperatorRow::Context {
            start: 1_000,
            end: 5_000,
            ctx: Ctx::Session(local(10)),
        },
        OperatorRow::Context {
            start: 5_000,
            end: 9_000,
            ctx: project("/work/a:b"),
        },
        OperatorRow::Context {
            start: 9_000,
            end: 12_000,
            ctx: Ctx::Session(remote()),
        },
        OperatorRow::Switch {
            at: 5_000,
            from: Ctx::Session(local(10)),
            to: project("/work/a:b"),
            reason: Reason::Project,
        },
        OperatorRow::Switch {
            at: 9_000,
            from: project("/work/a:b"),
            to: Ctx::Session(remote()),
            reason: Reason::Session,
        },
        OperatorRow::Switch {
            at: 11_000,
            from: Ctx::Session(remote()),
            to: Ctx::Session(local(10)),
            reason: Reason::Resumed,
        },
        OperatorRow::Recovery {
            start: 5_000,
            end: 8_000,
        },
        OperatorRow::Away {
            start: 20_000,
            end: 30_000,
        },
    ]
}

#[test]
fn should_create_the_four_operator_tables_with_a_rules_column_and_an_index_when_the_database_is_opened()
 {
    let conn = db("operator-persistence-tables");
    for (table, index) in [
        ("operator_contexts", "operator_contexts_start"),
        ("operator_switches", "operator_switches_at"),
        ("operator_recovery", "operator_recovery_start"),
        ("operator_away", "operator_away_start"),
    ] {
        let has_rules: i64 = conn
            .query_row(
                "SELECT count(*) FROM pragma_table_info(?1) WHERE name = 'rules'",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        let has_index: i64 = conn
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type = 'index' AND name = ?1",
                [index],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!((has_rules, has_index), (1, 1), "{table}");
    }
}

#[test]
fn should_return_every_row_kind_unchanged_when_written_and_read_back() {
    let mut conn = db("operator-persistence-roundtrip");
    write(&mut conn, &all_rows(), RULES).unwrap();
    assert_eq!(read(&conn, 0, 100_000).unwrap(), all_rows());
}

#[test]
fn should_stamp_the_rules_value_on_every_row_when_written() {
    let mut conn = db("operator-persistence-stamp");
    write(&mut conn, &all_rows(), 7).unwrap();
    for table in [
        "operator_contexts",
        "operator_switches",
        "operator_recovery",
        "operator_away",
    ] {
        assert!(count(&conn, table, "= 7") > 0, "{table}");
        assert_eq!(count(&conn, table, "!= 7"), 0, "{table}");
    }
}

#[test]
fn should_stamp_the_current_rules_when_rows_arrive_through_write_settled() {
    let mut conn = db("operator-persistence-settled");
    write_settled(
        &mut conn,
        &Settled {
            operator: all_rows(),
            ..Settled::default()
        },
    )
    .unwrap();
    assert_eq!(count(&conn, "operator_contexts", &format!("= {RULES}")), 3);
    assert_eq!(read(&conn, 0, 100_000).unwrap(), all_rows());
}

#[test]
fn should_store_a_row_once_when_it_is_written_twice() {
    let mut conn = db("operator-persistence-twice");
    write(&mut conn, &all_rows(), RULES).unwrap();
    write(&mut conn, &all_rows(), RULES).unwrap();
    assert_eq!(read(&conn, 0, 100_000).unwrap(), all_rows());
}

#[test]
fn should_return_a_span_that_straddles_the_window_start_when_it_began_earlier() {
    let mut conn = db("operator-persistence-straddle");
    write(&mut conn, &all_rows(), RULES).unwrap();
    let rows = read(&conn, 6_000, 10_000).unwrap();
    assert!(rows.contains(&OperatorRow::Context {
        start: 5_000,
        end: 9_000,
        ctx: project("/work/a:b")
    }));
    assert!(rows.contains(&OperatorRow::Recovery {
        start: 5_000,
        end: 8_000
    }));
}

#[test]
fn should_leave_out_spans_that_end_at_the_window_start_or_start_at_the_window_end() {
    let mut conn = db("operator-persistence-edges");
    write(&mut conn, &all_rows(), RULES).unwrap();
    let rows = read(&conn, 5_000, 9_000).unwrap();
    assert!(!rows.contains(&OperatorRow::Context {
        start: 1_000,
        end: 5_000,
        ctx: Ctx::Session(local(10))
    }));
    assert!(!rows.contains(&OperatorRow::Context {
        start: 9_000,
        end: 12_000,
        ctx: Ctx::Session(remote())
    }));
    assert!(
        rows.iter()
            .any(|row| matches!(row, OperatorRow::Switch { at: 5_000, .. }))
    );
    assert!(
        !rows
            .iter()
            .any(|row| matches!(row, OperatorRow::Switch { at: 9_000, .. }))
    );
}

#[test]
fn should_read_nothing_when_the_window_is_empty_or_holds_no_rows() {
    let mut conn = db("operator-persistence-empty");
    assert!(read(&conn, 0, 100).unwrap().is_empty());
    write(&mut conn, &all_rows(), RULES).unwrap();
    assert!(read(&conn, 50_000, 60_000).unwrap().is_empty());
}

#[test]
fn should_skip_a_row_when_its_stored_context_text_cannot_be_parsed() {
    let mut conn = db("operator-persistence-corrupt");
    write(&mut conn, &all_rows(), RULES).unwrap();
    conn.execute(
        "UPDATE operator_contexts SET ctx = 'garbage' WHERE start = 1000",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE operator_switches SET to_ctx = 's:l:x:y:z' WHERE at = 5000",
        [],
    )
    .unwrap();
    let rows = read(&conn, 0, 100_000).unwrap();
    assert_eq!(
        rows.iter()
            .filter(|row| matches!(row, OperatorRow::Context { .. }))
            .count(),
        2
    );
    assert_eq!(
        rows.iter()
            .filter(|row| matches!(row, OperatorRow::Switch { .. }))
            .count(),
        2
    );
}

#[test]
fn should_read_no_operator_rows_when_the_tables_are_missing_from_an_older_file() {
    let path = common::temp("operator-persistence-older").join("history.sqlite");
    let mut conn = open(&path).unwrap();
    write(&mut conn, &all_rows(), RULES).unwrap();
    conn.execute_batch("DROP TABLE operator_contexts; DROP TABLE operator_switches; DROP TABLE operator_recovery; DROP TABLE operator_away")
        .unwrap();
    let stored = switchboard::history::read_stored(&conn, 0, 100_000).unwrap();
    assert!(stored.operator.is_empty());
}

#[test]
fn should_fill_stored_operator_rows_when_a_window_is_read() {
    let mut conn = db("operator-persistence-stored");
    write(&mut conn, &all_rows(), RULES).unwrap();
    let stored = switchboard::history::read_stored(&conn, 0, 100_000).unwrap();
    assert_eq!(stored.operator, all_rows());
}

#[test]
fn should_round_trip_a_who_or_context_when_it_is_encoded_and_parsed() {
    let reported = Who::Local(AgentKey::Reported { serial: 9 });
    for who in [local(1), local(i32::MAX), reported, remote()] {
        assert_eq!(who_parse(&who_text(&who)), Some(who.clone()));
        let ctx = Ctx::Session(who);
        assert_eq!(ctx_parse(&ctx_text(&ctx)), Some(ctx));
    }
    for path in ["/a", "/a b/ü/c:d", "", "relative"] {
        assert_eq!(ctx_parse(&ctx_text(&project(path))), Some(project(path)));
    }
    assert_eq!(ctx_parse(&ctx_text(&Ctx::Elsewhere)), Some(Ctx::Elsewhere));
}

#[test]
fn should_return_none_when_a_who_or_context_text_is_malformed() {
    for text in [
        "",
        "x",
        "l:",
        "l:1",
        "l:1:2",
        "l:a:b:c",
        "l:1:2:zz",
        "r:host:nope",
        "s:",
        "s:e",
        "q:1",
    ] {
        assert_eq!(who_parse(text), None, "{text}");
    }
    for text in ["", "s:l:1", "z", "ee"] {
        assert_eq!(ctx_parse(text), None, "{text}");
    }
}

fn scenario(conn: &mut Connection, base: i64) {
    edges(
        conn,
        vec![
            window(base, 3, Some("/a")),
            (base + SEC, Edge::Input(true)),
            window(base + 10 * SEC, 3, Some("/b")),
            (base + 11 * SEC, Edge::Input(true)),
        ],
    );
}

fn scenario_rows(base: i64) -> Vec<OperatorRow> {
    vec![
        OperatorRow::Context {
            start: base,
            end: base + 10 * SEC,
            ctx: project("/a"),
        },
        OperatorRow::Switch {
            at: base + 10 * SEC,
            from: project("/a"),
            to: project("/b"),
            reason: Reason::Project,
        },
        OperatorRow::Recovery {
            start: base + 10 * SEC,
            end: base + 70 * SEC,
        },
    ]
}

#[test]
fn should_replay_stored_edges_into_rows_when_nothing_was_written_live() {
    let mut conn = db("operator-persistence-replay");
    scenario(&mut conn, D1 + 10 * 3_600_000);
    let rows = replay(&conn, D1, D2, OperatorRules::default()).unwrap();
    assert_eq!(rows, scenario_rows(D1 + 10 * 3_600_000));
}

#[test]
fn should_replay_nothing_when_there_are_no_edges() {
    let conn = db("operator-persistence-replay-empty");
    assert!(
        replay(&conn, D1, D2, OperatorRules::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn should_replace_old_rule_rows_when_a_day_is_rebuilt() {
    let mut conn = db("operator-persistence-rebuild-old");
    let base = D1 + 10 * 3_600_000;
    scenario(&mut conn, base);
    let stale = vec![OperatorRow::Away {
        start: base + 100 * SEC,
        end: base + 200 * SEC,
    }];
    write(&mut conn, &stale, 0).unwrap();
    let report = rebuild(&mut conn, D1, D2, OperatorRules::default()).unwrap();
    assert_eq!(report, Report { days: 1, rows: 3 });
    assert_eq!(read(&conn, D1, D2).unwrap(), scenario_rows(base));
    assert_eq!(count(&conn, "operator_away", "> -1"), 0);
    assert_eq!(count(&conn, "operator_contexts", &format!("= {RULES}")), 1);
}

#[test]
fn should_leave_current_rule_rows_alone_when_another_day_is_rebuilt() {
    let mut conn = db("operator-persistence-rebuild-current");
    edges(&mut conn, vec![(D1 + 5 * SEC, Edge::Input(true))]);
    scenario(&mut conn, D2 + 10 * 3_600_000);
    let kept = vec![OperatorRow::Away {
        start: D1 + 5 * SEC,
        end: D1 + 50 * SEC,
    }];
    write(&mut conn, &kept, RULES).unwrap();
    write(
        &mut conn,
        &[OperatorRow::Recovery {
            start: D2 + SEC,
            end: D2 + 2 * SEC,
        }],
        0,
    )
    .unwrap();
    let report = rebuild(&mut conn, D1, D3, OperatorRules::default()).unwrap();
    assert_eq!(report.days, 1);
    assert_eq!(read(&conn, D1, D2).unwrap(), kept);
    assert_eq!(
        read(&conn, D2, D3).unwrap(),
        scenario_rows(D2 + 10 * 3_600_000)
    );
}

#[test]
fn should_not_touch_rows_before_the_since_date_when_older_days_hold_old_rules() {
    let mut conn = db("operator-persistence-rebuild-since");
    edges(&mut conn, vec![(D1 + 5 * SEC, Edge::Input(true))]);
    scenario(&mut conn, D2 + 10 * 3_600_000);
    let before = vec![OperatorRow::Away {
        start: D1 + 5 * SEC,
        end: D1 + 50 * SEC,
    }];
    write(&mut conn, &before, 0).unwrap();
    write(
        &mut conn,
        &[OperatorRow::Away {
            start: D2 + 5 * SEC,
            end: D2 + 50 * SEC,
        }],
        0,
    )
    .unwrap();
    rebuild(&mut conn, D2, D3, OperatorRules::default()).unwrap();
    assert_eq!(read(&conn, D1, D2).unwrap(), before);
    assert_eq!(count(&conn, "operator_away", "= 0"), 1);
    assert_eq!(
        read(&conn, D2, D3).unwrap(),
        scenario_rows(D2 + 10 * 3_600_000)
    );
}

#[test]
fn should_build_rows_when_a_day_has_edges_but_no_rows_yet() {
    let mut conn = db("operator-persistence-rebuild-missing");
    scenario(&mut conn, D1 + 10 * 3_600_000);
    assert_eq!(
        rebuild(&mut conn, D1, D2, OperatorRules::default()).unwrap(),
        Report { days: 1, rows: 3 }
    );
}

#[test]
fn should_change_nothing_when_the_database_is_empty_or_already_current() {
    let mut conn = db("operator-persistence-rebuild-noop");
    assert_eq!(
        rebuild(&mut conn, D1, D2, OperatorRules::default()).unwrap(),
        Report::default()
    );
    write(&mut conn, &all_rows(), RULES).unwrap();
    assert_eq!(
        rebuild(&mut conn, 0, D3, OperatorRules::default()).unwrap(),
        Report::default()
    );
    assert_eq!(read(&conn, 0, 100_000).unwrap(), all_rows());
}

#[test]
fn should_give_the_same_rows_when_a_rebuild_runs_twice() {
    let mut conn = db("operator-persistence-rebuild-twice");
    scenario(&mut conn, D1 + 10 * 3_600_000);
    write(
        &mut conn,
        &[OperatorRow::Away {
            start: D1 + SEC,
            end: D1 + 9 * SEC,
        }],
        0,
    )
    .unwrap();
    rebuild(&mut conn, D1, D2, OperatorRules::default()).unwrap();
    let first = read(&conn, D1, D2).unwrap();
    rebuild(&mut conn, D1, D2, OperatorRules::default()).unwrap();
    assert_eq!(read(&conn, D1, D2).unwrap(), first);
}

#[test]
fn should_carry_a_window_held_across_midnight_into_the_rebuilt_day_when_the_day_before_is_current()
{
    let mut conn = db("operator-persistence-rebuild-midnight");
    edges(
        &mut conn,
        vec![
            window(D1 + 23 * 3_600_000, 3, Some("/a")),
            (D2 + 10 * SEC, Edge::Input(true)),
            window(D2 + 300 * SEC, 3, Some("/b")),
        ],
    );
    write(
        &mut conn,
        &[OperatorRow::Away {
            start: D1 + SEC,
            end: D1 + 2 * SEC,
        }],
        RULES,
    )
    .unwrap();
    rebuild(&mut conn, D1, D3, OperatorRules::default()).unwrap();
    let rows = read(&conn, D2, D3).unwrap();
    let expected = vec![
        OperatorRow::Context {
            start: D2,
            end: D2 + 300 * SEC,
            ctx: project("/a"),
        },
        OperatorRow::Switch {
            at: D2 + 300 * SEC,
            from: project("/a"),
            to: project("/b"),
            reason: Reason::Project,
        },
        OperatorRow::Recovery {
            start: D2 + 300 * SEC,
            end: D2 + 360 * SEC,
        },
    ];
    assert_eq!(rows, expected);
}

#[test]
fn should_take_the_day_boundary_from_the_utc_offset_when_rebuilding() {
    let mut conn = db("operator-persistence-rebuild-offset");
    let base = D1 + 22 * 3_600_000;
    scenario(&mut conn, base);
    let current = vec![OperatorRow::Away {
        start: D1 + SEC,
        end: D1 + 9 * SEC,
    }];
    write(&mut conn, &current, RULES).unwrap();
    write(
        &mut conn,
        &[OperatorRow::Away {
            start: base + 100 * SEC,
            end: base + 200 * SEC,
        }],
        0,
    )
    .unwrap();
    let settings = OperatorRules {
        utc_offset_ms: 3 * 3_600_000,
        ..OperatorRules::default()
    };
    let report = rebuild(&mut conn, D1, D3, settings).unwrap();
    assert_eq!(report.days, 1);
    assert_eq!(read(&conn, D1, D1 + 2 * 3_600_000).unwrap(), current);
    assert_eq!(read(&conn, base, D3).unwrap(), scenario_rows(base));
}

#[test]
fn should_replay_a_focus_edge_when_the_session_was_focused_before_the_window_edges() {
    let mut conn = db("operator-persistence-focus");
    let key = AgentKey::from_parts(10, 5, 7);
    let base = D1 + 10 * 3_600_000;
    write_settled(
        &mut conn,
        &Settled {
            focus: vec![(base, Focus::Local(key)), (base + 5 * SEC, Focus::None)],
            attention_edges: vec![(base + SEC, Edge::Input(true))],
            ..Settled::default()
        },
    )
    .unwrap();
    let rows = replay(&conn, D1, D2, OperatorRules::default()).unwrap();
    assert_eq!(
        rows,
        vec![OperatorRow::Context {
            start: base,
            end: base + 5 * SEC,
            ctx: Ctx::Session(Who::Local(key))
        }]
    );
}

#[test]
#[ignore]
fn should_read_a_day_of_rows_in_under_five_milliseconds_when_a_month_is_stored() {
    let mut conn = db("operator-persistence-timing");
    for day in 0..30 {
        let base = D1 + day * DAY;
        let mut rows = Vec::new();
        for n in 0..400 {
            let start = base + n * 60 * SEC;
            rows.push(OperatorRow::Context {
                start,
                end: start + 50 * SEC,
                ctx: Ctx::Session(local(n as i32 % 12)),
            });
        }
        for n in 0..80 {
            let at = base + n * 300 * SEC;
            rows.push(OperatorRow::Switch {
                at,
                from: project("/a"),
                to: Ctx::Session(local(n as i32)),
                reason: Reason::Session,
            });
            rows.push(OperatorRow::Recovery {
                start: at,
                end: at + 60 * SEC,
            });
        }
        for n in 0..15 {
            let start = base + n * 3_000 * SEC;
            rows.push(OperatorRow::Away {
                start,
                end: start + 200 * SEC,
            });
        }
        write(&mut conn, &rows, RULES).unwrap();
    }
    let reads = 20;
    let started = std::time::Instant::now();
    for _ in 0..reads {
        let rows = read(&conn, D1 + 15 * DAY, D1 + 16 * DAY).unwrap();
        assert!(rows.len() > 500);
    }
    let each = started.elapsed() / reads;
    assert!(each < std::time::Duration::from_millis(5), "{each:?}");
}
