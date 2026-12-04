mod common;

use std::collections::{BTreeMap, HashSet};
use switchboard::Harness;
use switchboard::model::events::{Descendant, Event, EventKind, TreeDiff};
use switchboard::model::tasks::ProcessOrigin;
use switchboard::process::{Process, ProcessKey, Trees};
use switchboard::sys::{ProcState, Stat};
use switchboard::wire;

const BOOT: u128 = 9;
const AT: i64 = 2_000;

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 7,
        boot: BOOT,
    }
}

fn descendant(pid: i32, command: Option<&str>) -> Descendant {
    Descendant {
        key: key(pid),
        ppid: 42,
        start: 1_500,
        command: command.map(str::to_owned),
        origin: ProcessOrigin::Tool,
        listening: false,
    }
}

fn diff(started: Vec<Descendant>, ended: Vec<ProcessKey>, listening: Vec<ProcessKey>) -> TreeDiff {
    TreeDiff {
        harness: key(42),
        full: false,
        more: false,
        started,
        ended,
        listening,
    }
}

fn push_key(out: &mut Vec<u8>, k: ProcessKey) {
    out.extend(k.pid.to_le_bytes());
    out.extend(k.starttime.to_le_bytes());
    out.extend(k.boot.to_le_bytes());
}

fn push_field(out: &mut Vec<u8>, tag: u8, bytes: &[u8]) {
    out.push(tag);
    out.extend((bytes.len() as u16).to_le_bytes());
    out.extend(bytes);
}

fn legacy(diff: &TreeDiff) -> Vec<u8> {
    let mut out = vec![1, 19];
    out.extend(AT.to_le_bytes());
    push_key(&mut out, diff.harness);
    out.push(u8::from(diff.full) | (u8::from(diff.more) << 1));
    let mut started = Vec::new();
    for d in &diff.started {
        let mut entry = Vec::new();
        push_key(&mut entry, d.key);
        entry.extend(d.ppid.to_le_bytes());
        entry.extend(d.start.to_le_bytes());
        entry.push(match d.origin {
            ProcessOrigin::Runner => 0,
            ProcessOrigin::Tool => 1,
            ProcessOrigin::Direct => 2,
            ProcessOrigin::Unknown => 3,
        });
        entry.push(u8::from(d.listening));
        entry.push(u8::from(d.command.is_some()));
        if let Some(command) = &d.command {
            entry.extend(command.as_bytes());
        }
        started.extend((entry.len() as u16).to_le_bytes());
        started.extend(entry);
    }
    push_field(&mut out, 1, &started);
    for (tag, keys) in [(2, &diff.ended), (3, &diff.listening)] {
        let mut joined = Vec::new();
        for k in keys {
            push_key(&mut joined, *k);
        }
        push_field(&mut out, tag, &joined);
    }
    out
}

fn encode(diff: &TreeDiff) -> Vec<u8> {
    wire::encode(&Event {
        at: AT,
        kind: EventKind::ProcessTreeObserved(diff.clone()),
    })
    .unwrap()
}

fn decode(bytes: &[u8]) -> TreeDiff {
    match wire::decode(bytes).unwrap().kind {
        EventKind::ProcessTreeObserved(diff) => diff,
        other => panic!("{other:?}"),
    }
}

type Row = (i32, i64, Option<String>, bool, bool);

fn replay(diffs: &[TreeDiff]) -> BTreeMap<(i32, u64), Row> {
    let mut tree = BTreeMap::new();
    for diff in diffs {
        if diff.full && !diff.more {
            tree.clear();
        }
        for k in &diff.ended {
            tree.remove(&(k.pid, k.starttime));
        }
        for d in &diff.started {
            tree.insert(
                (d.key.pid, d.key.starttime),
                (
                    d.ppid,
                    d.start,
                    d.command.clone(),
                    d.listening,
                    d.origin == ProcessOrigin::Tool,
                ),
            );
        }
        for k in &diff.listening {
            if let Some(row) = tree.get_mut(&(k.pid, k.starttime)) {
                row.3 = true;
            }
        }
    }
    tree
}

fn sequence() -> Vec<TreeDiff> {
    let long = "/opt/google/chrome/chrome --type=renderer --crashpad-handler-pid=0 --enable-crash-reporter";
    vec![
        TreeDiff {
            full: true,
            ..diff(
                vec![
                    descendant(50, Some(long)),
                    descendant(51, Some(long)),
                    descendant(52, None),
                ],
                vec![],
                vec![],
            )
        },
        diff(
            vec![
                descendant(53, Some(long)),
                descendant(54, Some("x")),
                descendant(55, Some("x")),
            ],
            vec![key(50)],
            vec![key(51)],
        ),
        diff(vec![], vec![key(52), key(53)], vec![]),
        diff(vec![descendant(56, Some(""))], vec![key(54)], vec![]),
    ]
}

#[test]
fn should_decode_a_legacy_record_when_replaying_old_journal_rows() {
    for d in sequence() {
        assert_eq!(decode(&legacy(&d)), d);
    }
}

#[test]
fn should_rebuild_the_same_tree_when_compacted_diffs_replace_the_legacy_encoding() {
    let old: Vec<TreeDiff> = sequence().iter().map(|d| decode(&legacy(d))).collect();
    let new: Vec<TreeDiff> = sequence().iter().map(|d| decode(&encode(d))).collect();
    assert_eq!(new, old);
    assert_eq!(replay(&new), replay(&old));
    assert_eq!(replay(&new).len(), 3);
}

#[test]
fn should_encode_smaller_than_legacy_when_siblings_share_a_boot_and_a_command() {
    let d = &sequence()[0];
    assert!(encode(d).len() < legacy(d).len());
}

#[test]
fn should_keep_every_command_when_equal_commands_are_not_adjacent() {
    let d = diff(
        vec![
            descendant(50, Some("a")),
            descendant(51, Some("b")),
            descendant(52, Some("a")),
            descendant(53, None),
            descendant(54, Some("a")),
        ],
        vec![],
        vec![],
    );
    assert_eq!(decode(&encode(&d)), d);
}

#[test]
fn should_round_trip_when_a_key_has_a_different_boot_than_the_harness() {
    let other = ProcessKey {
        boot: BOOT + 1,
        ..key(60)
    };
    let d = diff(
        vec![Descendant {
            key: other,
            ..descendant(60, Some("a"))
        }],
        vec![other],
        vec![other],
    );
    assert_eq!(decode(&encode(&d)), d);
    assert_eq!(encode(&d), legacy(&d));
}

#[test]
fn should_round_trip_when_a_chunk_is_empty_or_full() {
    let empty = diff(vec![], vec![], vec![]);
    assert_eq!(decode(&encode(&empty)), empty);
    let full = diff(
        (0..wire::TREE_CHUNK as i32)
            .map(|n| descendant(100 + n, Some("same")))
            .collect(),
        (1..=wire::TREE_CHUNK as i32).map(key).collect(),
        vec![],
    );
    let bytes = encode(&full);
    assert!(bytes.len() <= wire::MAX_RECORD);
    assert_eq!(decode(&bytes), full);
}

#[test]
fn should_reject_a_compact_record_when_it_is_truncated() {
    let bytes = encode(&sequence()[1]);
    for cut in 0..bytes.len() {
        assert!(wire::decode(&bytes[..cut]).is_err(), "cut {cut}");
    }
}

#[test]
fn should_reject_a_compact_record_when_the_first_entry_repeats_a_previous_command() {
    let mut bytes = encode(&diff(
        vec![descendant(50, Some("a")), descendant(51, Some("a"))],
        vec![],
        vec![],
    ));
    let at = bytes.windows(3).position(|w| w == [1, 0, 2]).unwrap();
    bytes[at + 2] = 3;
    assert!(wire::decode(&bytes).is_err());
    let mut first = encode(&diff(vec![descendant(50, Some("a"))], vec![], vec![]));
    let at = first.windows(3).position(|w| w == [1, 0, 1]).unwrap();
    first[at + 2] = 2;
    assert!(wire::decode(&first).is_err());
}

#[test]
fn should_reject_a_compact_record_when_a_pid_is_not_positive() {
    let mut d = diff(vec![], vec![key(5)], vec![]);
    d.ended[0].pid = 0;
    assert!(wire::decode(&encode(&d)).is_err());
}

fn stat(pid: i32, ppid: i32, starttime: u64, comm: &str) -> Stat {
    Stat {
        pid,
        ppid,
        tty: 0,
        starttime,
        state: ProcState::Sleeping,
        comm: comm.to_owned(),
    }
}

fn harness() -> Process {
    Process {
        pid: 100,
        ppid: 1,
        tty: 34816,
        harness: Harness::Claude,
        cwd: None,
        state: ProcState::Sleeping,
        starttime: 10,
        boot: BOOT,
        parent: None,
    }
}

fn observe(trees: &mut Trees, stats: &[Stat], now: i64) -> Vec<TreeDiff> {
    common::default_config();
    let diffs = trees.observe(
        &[harness()],
        stats,
        BOOT,
        |pid| {
            Some(if pid == 100 {
                vec!["claude".into()]
            } else {
                vec!["/usr/bin/node".into(), "--flag".into(), "server.js".into()]
            })
        },
        |_| HashSet::new(),
        |starttime| Some(starttime as i64),
        now,
    );
    diffs.iter().map(|d| decode(&encode(d))).collect()
}

fn stats(child_start: u64) -> Vec<Stat> {
    vec![
        Stat {
            tty: 34816,
            ..stat(100, 1, 10, "claude")
        },
        stat(101, 100, child_start, "node"),
    ]
}

#[test]
fn should_send_the_command_again_when_a_pid_is_reused_with_a_new_starttime() {
    let mut trees = Trees::default();
    let first = observe(&mut trees, &stats(20), 1_000);
    assert_eq!(
        first[0].started[0].command.as_deref(),
        Some("/usr/bin/node --flag server.js")
    );
    let reused = observe(&mut trees, &stats(90), 1_500);
    assert_eq!(
        reused[0].ended,
        vec![ProcessKey {
            pid: 101,
            starttime: 20,
            boot: BOOT
        }]
    );
    assert_eq!(
        reused[0].started[0].key,
        ProcessKey {
            pid: 101,
            starttime: 90,
            boot: BOOT
        }
    );
    assert_eq!(
        reused[0].started[0].command.as_deref(),
        Some("/usr/bin/node --flag server.js")
    );
}

#[test]
fn should_send_full_commands_again_when_the_daemon_restarts_with_no_prior_state() {
    let first = observe(&mut Trees::default(), &stats(20), 1_000);
    let restarted = observe(&mut Trees::default(), &stats(20), 9_000);
    assert!(restarted[0].full);
    assert_eq!(restarted[0].started, first[0].started);
    assert!(restarted[0].started[0].command.is_some());
}

#[cfg(feature = "history")]
#[test]
#[ignore]
fn should_replay_a_real_journal_day_to_the_same_tree_when_re_encoded() {
    let path = std::env::var("SWITCHBOARD_P3_DB").unwrap_or_else(|_| {
        format!(
            "{}/.cache/switchboard-p3/h.sqlite",
            std::env::var("HOME").unwrap()
        )
    });
    let conn =
        rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    let mut stmt = conn
        .prepare("select bytes from events where kind = 19 order by seq")
        .unwrap();
    let rows: Vec<Vec<u8>> = stmt
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let (mut old_bytes, mut new_bytes) = (0, 0);
    let mut old = Vec::new();
    let mut new = Vec::new();
    for bytes in &rows {
        let before = decode(bytes);
        let encoded = encode(&before);
        old_bytes += bytes.len();
        new_bytes += encoded.len();
        assert_eq!(decode(&encoded), before);
        old.push(before);
        new.push(decode(&encoded));
    }
    assert_eq!(replay(&new), replay(&old));
    eprintln!(
        "kind 19: {} records, {old_bytes} -> {new_bytes} bytes",
        rows.len()
    );
}
