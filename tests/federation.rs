use serde_json::{Value, json};
use std::collections::HashMap;
use switchboard::{
    Harness,
    federation::*,
    model::events::{Focus, Place},
    model::live::Target,
    process::ProcessKey,
};
use tokio::io::BufReader;

const BOOT: &str = "00000000000000000000000000000001";

fn row(pid: i64, start: u64, status: u8) -> Value {
    json!({"pid": pid, "starttime": start, "boot": BOOT, "tty": 5, "title": "task", "project": "proj",
        "session": "s", "observed_at": 10, "status": status, "status_since": 11, "agent": "claude",
        "children": 1, "cwd": "/srv/x", "workspace": 3, "focused": true})
}

fn snapshot(version: u64, rows: Vec<Value>) -> Vec<u8> {
    json!({"v": 2, "version": version, "hostname": "box", "publisher_pid": 9, "publisher_started": 50,
        "publisher_boot": BOOT, "targets": rows})
    .to_string()
    .into_bytes()
}

fn line(version: u64, rows: Vec<Value>) -> Line {
    parse_line(&snapshot(version, rows)).unwrap()
}

fn hosts_with(rows: Vec<Value>) -> Hosts {
    let mut hosts = Hosts::new(&["alpha".to_owned(), "beta".to_owned()]);
    hosts.apply("alpha", line(1, rows), 1000);
    hosts
}

fn value(pid: i64, start: u64) -> String {
    format!("box:boot:{BOOT}:pid:{pid}:start:{start}")
}

#[test]
fn should_keep_valid_hosts_when_the_file_has_comments_blanks_and_junk() {
    let text = "# mine\nalpha\n\n  beta.example  # work\n-oProxyCommand=x\nbad host\nhost:22\nalpha\nuser@gamma\n";
    assert_eq!(parse_hosts(text), ["alpha", "beta.example"]);
}

#[test]
fn should_return_no_hosts_when_the_file_is_empty() {
    assert!(parse_hosts("").is_empty());
}

#[tokio::test]
async fn should_discard_the_partial_line_when_the_host_drops_mid_line() {
    let mut reader = BufReader::new(&b"{\"a\":1}\n{\"b\":"[..]);
    assert_eq!(
        read_line(&mut reader, 100).await.unwrap(),
        Read::Line(b"{\"a\":1}".to_vec())
    );
    assert_eq!(read_line(&mut reader, 100).await.unwrap(), Read::Eof);
}

#[tokio::test]
async fn should_skip_an_oversized_line_when_the_next_line_is_fine() {
    let mut data = vec![b'x'; 5000];
    data.extend_from_slice(b"\nok\n");
    let mut reader = BufReader::with_capacity(16, &data[..]);
    assert_eq!(read_line(&mut reader, 100).await.unwrap(), Read::TooLong);
    assert_eq!(
        read_line(&mut reader, 100).await.unwrap(),
        Read::Line(b"ok".to_vec())
    );
}

#[tokio::test]
async fn should_accept_a_line_exactly_at_the_limit() {
    let mut reader = BufReader::with_capacity(4, &b"abcdef\n"[..]);
    assert_eq!(
        read_line(&mut reader, 6).await.unwrap(),
        Read::Line(b"abcdef".to_vec())
    );
}

#[test]
fn should_reject_a_line_when_it_is_truncated_json() {
    assert!(parse_line(b"{\"v\":2,\"version\":").is_err());
    assert!(parse_line(b"").is_err());
    assert!(parse_line(b"\xff\xfe").is_err());
}

#[test]
fn should_reject_a_snapshot_when_the_contract_version_differs() {
    assert!(parse_line(br#"{"v":1,"version":1,"targets":[]}"#).is_err());
}

#[test]
fn should_reject_a_snapshot_when_the_publisher_identity_is_missing() {
    assert!(parse_line(br#"{"v":2,"version":1,"targets":[]}"#).is_err());
}

#[test]
fn should_parse_a_heartbeat_when_the_line_says_so() {
    let line = parse_line(br#"{"v":2,"heartbeat":true,"hostname":"box"}"#).unwrap();
    assert_eq!(
        line,
        Line::Heartbeat {
            hostname: Some("box".into()),
            forced: false
        }
    );
}

#[test]
fn should_ignore_a_hostname_when_it_contains_odd_characters() {
    let line = parse_line(br#"{"v":2,"heartbeat":true,"hostname":"a b:c"}"#).unwrap();
    assert_eq!(
        line,
        Line::Heartbeat {
            hostname: None,
            forced: false
        }
    );
}

#[test]
fn should_drop_rows_when_they_are_malformed_or_already_remote() {
    let mut bad_boot = row(2, 1, 1);
    bad_boot["boot"] = "zz".into();
    let mut forwarded = row(3, 1, 1);
    forwarded["remote"] = true.into();
    let rows = vec![row(1, 1, 1), bad_boot, row(0, 1, 1), forwarded, json!(7)];
    let Line::Snapshot { snapshot, .. } = line(1, rows) else {
        panic!()
    };
    assert_eq!(snapshot.rows.len(), 1);
}

#[test]
fn should_strip_control_characters_and_cap_length_when_a_row_has_hostile_text() {
    let mut hostile = row(1, 1, 3);
    hostile["title"] = format!("a\x1b[2J\n{}", "z".repeat(1000)).into();
    let Line::Snapshot { snapshot, .. } = line(1, vec![hostile]) else {
        panic!()
    };
    let title = snapshot.rows[0].fields["title"].as_str().unwrap();
    assert!(!title.contains('\x1b') && !title.contains('\n'));
    assert_eq!(title.chars().count(), 256);
}

#[test]
fn should_treat_an_unknown_status_as_unknown_when_the_code_is_out_of_range() {
    let Line::Snapshot { snapshot, .. } = line(1, vec![row(1, 1, 99)]) else {
        panic!()
    };
    assert_eq!(snapshot.rows[0].status, 0);
}

#[test]
fn should_cap_the_row_count_when_a_snapshot_is_huge() {
    let rows = (1..=400).map(|pid| row(pid, 1, 1)).collect();
    let Line::Snapshot { snapshot, .. } = line(1, rows) else {
        panic!()
    };
    assert_eq!(snapshot.rows.len(), 256);
}

#[test]
fn should_ignore_a_duplicate_version_when_the_same_snapshot_arrives_twice() {
    let mut hosts = hosts_with(vec![row(1, 1, 1)]);
    assert!(!hosts.apply("alpha", line(1, vec![row(2, 1, 1)]), 1001));
    assert_eq!(hosts.rows().next().unwrap().0.pid, 1);
}

#[test]
fn should_ignore_an_older_version_when_snapshots_arrive_reordered() {
    let mut hosts = hosts_with(vec![]);
    assert!(hosts.apply("alpha", line(5, vec![row(5, 1, 1)]), 1001));
    assert!(!hosts.apply("alpha", line(4, vec![row(4, 1, 1)]), 1002));
    assert_eq!(hosts.rows().next().unwrap().0.pid, 5);
}

#[test]
fn should_accept_a_lower_version_when_a_newer_daemon_published_it() {
    let mut hosts = hosts_with(vec![row(1, 1, 1)]);
    let mut restarted = json!({"v": 2, "version": 1, "publisher_pid": 9, "publisher_started": 99,
        "publisher_boot": BOOT, "targets": [row(7, 1, 1)]});
    restarted["version"] = 1.into();
    let newer = parse_line(restarted.to_string().as_bytes()).unwrap();
    assert!(hosts.apply("alpha", newer, 1001));
    assert_eq!(hosts.rows().next().unwrap().0.pid, 7);
}

#[test]
fn should_reject_a_snapshot_when_it_comes_from_an_older_daemon_of_the_same_boot() {
    let mut hosts = hosts_with(vec![row(1, 1, 1)]);
    let old = json!({"v": 2, "version": 99, "publisher_pid": 8, "publisher_started": 10,
        "publisher_boot": BOOT, "targets": [row(7, 1, 1)]});
    assert!(!hosts.apply(
        "alpha",
        parse_line(old.to_string().as_bytes()).unwrap(),
        1001
    ));
    assert_eq!(hosts.rows().next().unwrap().0.pid, 1);
}

#[test]
fn should_ignore_lines_when_the_host_is_not_configured() {
    let mut hosts = Hosts::new(&["alpha".into()]);
    assert!(!hosts.apply("mallory", line(1, vec![row(1, 1, 1)]), 1));
    assert_eq!(hosts.rows().count(), 0);
}

#[test]
fn should_mark_the_host_stale_when_the_transport_drops() {
    let mut hosts = hosts_with(vec![row(1, 1, 1)]);
    assert!(!hosts.stale("alpha", 2000));
    hosts.disconnected("alpha", "gone", 0);
    assert!(hosts.stale("alpha", 2000));
    assert_eq!(hosts.rows().count(), 1);
    hosts.apply(
        "alpha",
        Line::Heartbeat {
            hostname: None,
            forced: false,
        },
        3000,
    );
    assert!(!hosts.stale("alpha", 3001));
}

#[test]
fn should_mark_the_host_stale_when_the_stream_goes_silent() {
    let hosts = hosts_with(vec![row(1, 1, 1)]);
    assert!(!hosts.stale("alpha", 1000 + SILENT_MS));
    assert!(hosts.stale("alpha", 1001 + SILENT_MS));
}

#[test]
fn should_drop_rows_when_the_host_stays_stale_past_the_bound() {
    let mut hosts = hosts_with(vec![row(1, 1, 1)]);
    hosts.disconnected("alpha", "gone", 0);
    hosts.expire(1000 + DROP_MS);
    assert_eq!(hosts.rows().count(), 1);
    hosts.expire(1001 + DROP_MS);
    assert_eq!(hosts.rows().count(), 0);
}

#[test]
fn should_treat_a_host_that_never_connected_as_stale() {
    assert!(Hosts::new(&["alpha".into()]).stale("alpha", 0));
    assert!(Hosts::new(&[]).stale("nope", 0));
}

#[test]
fn should_round_trip_the_selector_when_a_remote_key_is_formatted() {
    let key =
        RemoteKey::from_selector(&format!("host:alpha:boot:{BOOT}:pid:42:start:100")).unwrap();
    assert_eq!(
        key,
        RemoteKey {
            host: "alpha".into(),
            boot: BOOT.into(),
            pid: 42,
            starttime: 100
        }
    );
    assert_eq!(RemoteKey::from_selector(&key.selector()), Some(key));
}

#[test]
fn should_reject_a_selector_when_it_is_malformed() {
    for bad in [
        "boot:00000000000000000000000000000001:pid:42:start:100",
        "host:alpha:pid:42:start:100",
        "host::boot:00000000000000000000000000000001:pid:42:start:100",
        "host:alpha:boot:short:pid:42:start:100",
        "host:alpha:boot:00000000000000000000000000000001:pid:-1:start:100",
        "host:alpha:boot:00000000000000000000000000000001:pid:42:start:100:extra",
    ] {
        assert_eq!(RemoteKey::from_selector(bad), None, "{bad}");
    }
}

#[test]
fn should_never_equal_a_local_row_when_a_remote_key_has_the_same_numbers() {
    let local = ProcessKey {
        pid: 42,
        starttime: 100,
        boot: 1,
    };
    let remote = RemoteKey {
        host: "alpha".into(),
        boot: BOOT.into(),
        pid: 42,
        starttime: 100,
    };
    assert_ne!(RowId::Local(local.into()), RowId::Remote(remote));
}

#[test]
fn should_keep_hosts_apart_when_two_hosts_run_the_same_pid() {
    let mut hosts = Hosts::new(&["alpha".into(), "beta".into()]);
    hosts.apply("alpha", line(1, vec![row(42, 100, 1)]), 1);
    hosts.apply("beta", line(1, vec![row(42, 100, 1)]), 1);
    let keys: Vec<_> = hosts.rows().map(|(k, _)| k).collect();
    assert_eq!(keys.len(), 2);
    assert_ne!(keys[0], keys[1]);
}

#[test]
fn should_bind_the_pane_when_the_session_is_known() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let mut bindings = Bindings::default();
    let key = bindings
        .bind(&hosts, &value(42, 100), (7, 1, 3), 0)
        .unwrap();
    assert_eq!(bindings.bound[&key], (7, 1, 3));
}

#[test]
fn should_reject_the_bind_when_the_starttime_is_stale() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let mut bindings = Bindings::default();
    assert_eq!(
        bindings.bind(&hosts, &value(42, 99), (7, 1, 3), 0),
        Err(BindError::StaleStart)
    );
    bindings.retry(&hosts, 1);
    assert!(bindings.bound.is_empty());
}

#[test]
fn should_reject_the_bind_when_the_user_var_names_an_unknown_host() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let mut bindings = Bindings::default();
    let other = format!("stranger:boot:{BOOT}:pid:42:start:100");
    assert_eq!(
        bindings.bind(&hosts, &other, (7, 1, 3), 0),
        Err(BindError::UnknownHost)
    );
}

#[test]
fn should_reject_the_bind_when_the_value_is_malformed() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let mut bindings = Bindings::default();
    for bad in ["", "box", "box:", "box:pid:1", "box:boot:x:pid:1:start:1"] {
        assert_eq!(
            bindings.bind(&hosts, bad, (7, 1, 3), 0),
            Err(BindError::Malformed),
            "{bad}"
        );
    }
}

#[test]
fn should_bind_later_when_the_snapshot_arrives_after_the_user_var() {
    let mut hosts = hosts_with(vec![]);
    let mut bindings = Bindings::default();
    assert_eq!(
        bindings.bind(&hosts, &value(42, 100), (7, 1, 3), 0),
        Err(BindError::UnknownSession)
    );
    hosts.apply("alpha", line(2, vec![row(42, 100, 1)]), 1100);
    bindings.retry(&hosts, 1100);
    assert_eq!(bindings.bound.len(), 1);
}

#[test]
fn should_forget_a_pending_bind_when_it_waits_too_long() {
    let mut hosts = hosts_with(vec![]);
    let mut bindings = Bindings::default();
    let _ = bindings.bind(&hosts, &value(42, 100), (7, 1, 3), 0);
    hosts.apply("alpha", line(2, vec![row(42, 100, 1)]), 1100);
    bindings.retry(&hosts, PENDING_MS + 1);
    assert!(bindings.bound.is_empty());
}

#[test]
fn should_move_the_binding_when_a_pane_shows_a_new_session() {
    let hosts = hosts_with(vec![row(42, 100, 1), row(43, 101, 1)]);
    let mut bindings = Bindings::default();
    bindings
        .bind(&hosts, &value(42, 100), (7, 1, 3), 0)
        .unwrap();
    bindings
        .bind(&hosts, &value(43, 101), (7, 1, 3), 0)
        .unwrap();
    assert_eq!(bindings.bound.len(), 1);
    assert_eq!(bindings.bound.keys().next().unwrap().pid, 43);
}

#[test]
fn should_drop_the_binding_when_the_session_leaves_the_snapshot() {
    let mut hosts = hosts_with(vec![row(42, 100, 1)]);
    let mut bindings = Bindings::default();
    bindings
        .bind(&hosts, &value(42, 100), (7, 1, 3), 0)
        .unwrap();
    hosts.apply("alpha", line(2, vec![]), 1100);
    bindings.prune(&hosts);
    assert!(bindings.bound.is_empty());
}

#[test]
fn should_parse_pane_bind_when_the_command_is_well_formed() {
    assert_eq!(
        parse_pane_bind("pane-bind box:x 7 1 3"),
        Some(("box:x".into(), (7, 1, 3)))
    );
    assert_eq!(parse_pane_bind("pane-bind box:x 7 1"), None);
    assert_eq!(parse_pane_bind("pane-bind box:x 7 1 3 4"), None);
    assert_eq!(parse_pane_bind("pane-bind box:x a 1 3"), None);
}

fn place(workspace: i64, x: i64) -> Place {
    Place {
        workspace,
        x,
        y: 0,
        tab: 0,
        col: 0,
        row: 0,
    }
}

fn target(pid: i32, place: Option<Place>) -> Target {
    Target {
        key: ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        }
        .into(),
        location: Some(switchboard::model::location::Location::Tty(1)),
        title: String::new(),
        project: String::new(),
        session: None,
        observed_at: pid.into(),
        status: switchboard::model::status::Status::Idle,
        suspended: false,
        status_since: 0,
        harness: Harness::Claude,
        cwd: None,
        children: 0,
        children_seen: 0,
        provider: None,
        model: None,
        subagents: Vec::new(),
        waiting_on: Vec::new(),
        services: Vec::new(),
        parent: None,
        place,
    }
}

fn rendered(hosts: &Hosts, bound: &[(i64, PaneId, Option<Place>)], now: i64) -> Vec<RemoteRow> {
    let mut bindings = Bindings::default();
    let mut panes = HashMap::new();
    for (pid, pane, place) in bound {
        bindings.bind(hosts, &value(*pid, 100), *pane, 0).unwrap();
        panes.insert(*pane, *place);
    }
    render(hosts, &bindings, &panes, now)
}

fn names(merged: &[Merged]) -> Vec<String> {
    merged
        .iter()
        .map(|m| match m {
            Merged::Local(_, t) => format!("local{}", t.key.process().unwrap().pid),
            Merged::Remote(r) => format!("{}{}", r.key.host, r.key.pid),
        })
        .collect()
}

#[test]
fn should_sort_a_bound_remote_row_by_its_local_pane_when_merging() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let remote = rendered(&hosts, &[(42, (7, 1, 3), Some(place(1, 50)))], 1001);
    let local = vec![
        target(1, Some(place(1, 10))),
        target(2, Some(place(1, 90))),
        target(3, None),
    ];
    assert_eq!(
        names(&merge(&local, &remote)),
        ["local1", "alpha42", "local2", "local3"]
    );
}

#[test]
fn should_put_unbound_remote_rows_after_unplaced_local_rows_then_by_host() {
    let mut hosts = Hosts::new(&["alpha".into(), "beta".into()]);
    hosts.apply("beta", line(1, vec![row(5, 100, 1)]), 1);
    hosts.apply("alpha", line(1, vec![row(6, 100, 1)]), 1);
    let remote = rendered(&hosts, &[], 2);
    let local = vec![target(3, None), target(1, Some(place(1, 10)))];
    assert_eq!(
        names(&merge(&local, &remote)),
        ["local1", "local3", "alpha6", "beta5"]
    );
}

#[test]
fn should_keep_the_local_order_when_there_are_no_remote_rows() {
    let local = vec![
        target(1, Some(place(1, 10))),
        target(2, Some(place(-1, 0))),
        target(3, None),
    ];
    assert_eq!(names(&merge(&local, &[])), ["local1", "local2", "local3"]);
}

#[test]
fn should_render_unbound_rows_as_not_navigable_and_stale_when_the_host_dropped() {
    let mut hosts = hosts_with(vec![row(42, 100, 3)]);
    hosts.disconnected("alpha", "gone", 0);
    let rows = rendered(&hosts, &[], 1001);
    let json = &rows[0].json;
    assert_eq!(json["navigable"], false);
    assert_eq!(json["stale"], true);
    assert_eq!(json["remote"], true);
    assert_eq!(json["status_name"], "permission");
    assert_eq!(
        json["selector"],
        format!("host:alpha:boot:{BOOT}:pid:42:start:100")
    );
    assert_eq!(json["workspace"], Value::Null);
}

#[test]
fn should_render_bound_rows_as_navigable_with_the_local_workspace() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let rows = rendered(&hosts, &[(42, (7, 1, 3), Some(place(4, 0)))], 1001);
    assert_eq!(rows[0].json["navigable"], true);
    assert_eq!(rows[0].json["workspace"], 4);
    assert_eq!(rows[0].pane, Some((7, 1, 3)));
}

#[test]
fn should_pass_remote_status_and_children_through_unchanged() {
    let hosts = hosts_with(vec![row(42, 100, 4)]);
    let rows = rendered(&hosts, &[], 1001);
    assert_eq!(rows[0].status, 4);
    assert_eq!(rows[0].json["children"], 1);
    assert_eq!(rows[0].json["status"], 4);
}

fn view_of(targets: Vec<Target>) -> switchboard::model::live::LiveView {
    switchboard::model::live::LiveView {
        version: 10,
        generated_at: 1,
        targets,
        omitted: 0,
    }
}

fn remote_rows(hosts: &Hosts, bound: &[(i64, PaneId, Option<Place>)]) -> Vec<RemoteRow> {
    rendered(hosts, bound, 1001)
}

fn local_id(pid: i32) -> RowId {
    RowId::Local(
        ProcessKey {
            pid,
            starttime: 1,
            boot: 1,
        }
        .into(),
    )
}

fn remote_id(pid: i64) -> RowId {
    RowId::Remote(RemoteKey {
        host: "alpha".into(),
        boot: BOOT.into(),
        pid,
        starttime: 100,
    })
}

#[test]
fn should_cycle_through_remote_rows_when_moving_next_from_a_local_row() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let remote = remote_rows(&hosts, &[(42, (7, 1, 3), Some(place(1, 50)))]);
    let view = view_of(vec![
        target(1, Some(place(1, 10))),
        target(2, Some(place(1, 90))),
    ]);
    let next = |from: RowId, cmd: &str| {
        switchboard::nav::choose_any(&view, &remote, Some(&from), cmd, false)
    };
    assert_eq!(next(local_id(1), "next"), Some(remote_id(42)));
    assert_eq!(next(remote_id(42), "next"), Some(local_id(2)));
    assert_eq!(next(local_id(2), "next"), Some(local_id(1)));
    assert_eq!(next(local_id(1), "prev"), Some(local_id(2)));
    assert_eq!(next(remote_id(42), "prev"), Some(local_id(1)));
}

#[test]
fn should_start_at_the_first_row_when_nothing_is_selected() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let remote = remote_rows(&hosts, &[]);
    let view = view_of(vec![]);
    assert_eq!(
        switchboard::nav::choose_any(&view, &remote, None, "next", false),
        Some(remote_id(42))
    );
    assert_eq!(
        switchboard::nav::choose_any(&view, &[], None, "next", false),
        None
    );
}

#[test]
fn should_include_remote_rows_in_attention_when_they_need_permission() {
    let hosts = hosts_with(vec![row(42, 100, 3)]);
    let remote = remote_rows(&hosts, &[]);
    let view = view_of(vec![target(1, None)]);
    let pick = |from: Option<RowId>| {
        switchboard::nav::choose_any(&view, &remote, from.as_ref(), "attention", false)
    };
    assert_eq!(pick(Some(local_id(1))), Some(remote_id(42)));
    assert_eq!(pick(Some(remote_id(42))), None);
}

#[test]
fn should_skip_non_permission_rows_when_cycling_in_attention_mode() {
    let hosts = hosts_with(vec![row(42, 100, 3)]);
    let remote = remote_rows(&hosts, &[]);
    let view = view_of(vec![target(1, None)]);
    let next = switchboard::nav::choose_any(&view, &remote, Some(&local_id(1)), "next", true);
    assert_eq!(next, Some(remote_id(42)));
}

#[test]
fn should_find_a_remote_row_when_focusing_by_host_selector() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let remote = remote_rows(&hosts, &[]);
    let view = view_of(vec![]);
    let focus = |id: &str| {
        switchboard::nav::choose_any(&view, &remote, None, &format!("focus {id}"), false)
    };
    assert_eq!(
        focus(&format!("host:alpha:boot:{BOOT}:pid:42:start:100")),
        Some(remote_id(42))
    );
    assert_eq!(
        focus(&format!("host:alpha:boot:{BOOT}:pid:42:start:101")),
        None
    );
    assert_eq!(
        focus(&format!("host:beta:boot:{BOOT}:pid:42:start:100")),
        None
    );
    assert_eq!(focus("host:alpha"), None);
}

#[test]
fn should_not_match_a_local_row_when_a_host_selector_carries_local_numbers() {
    let view = view_of(vec![target(42, None)]);
    let got = switchboard::nav::choose_any(
        &view,
        &[],
        None,
        &format!("focus host:alpha:boot:{BOOT}:pid:42:start:1"),
        false,
    );
    assert_eq!(got, None);
}

#[test]
fn should_still_focus_local_rows_when_remote_rows_exist() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let remote = remote_rows(&hosts, &[]);
    let view = view_of(vec![target(7, None)]);
    let got = switchboard::nav::choose_any(&view, &remote, None, "focus 7:1", false);
    assert_eq!(got, Some(local_id(7)));
}

#[test]
fn should_interleave_remote_rows_into_the_published_targets_when_combining() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let remote = RemoteView {
        revision: 3,
        rows: remote_rows(&hosts, &[(42, (7, 1, 3), Some(place(1, 50)))]),
        hosts: Vec::new(),
    };
    let view = view_of(vec![
        target(1, Some(place(1, 10))),
        target(2, Some(place(1, 90))),
    ]);
    let mut json = view.json();
    switchboard::feed::combine(&mut json, &view, &remote, &Focus::None);
    let pids: Vec<i64> = json["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["pid"].as_i64().unwrap())
        .collect();
    assert_eq!(pids, [1, 42, 2]);
    assert_eq!(json["version"], 13);
    assert_eq!(json["targets"][1]["remote"], true);
}

#[test]
fn should_mark_only_the_focused_remote_row_when_combining_with_a_remote_focus() {
    let hosts = hosts_with(vec![row(42, 100, 1), row(43, 100, 2)]);
    let remote = RemoteView {
        revision: 1,
        rows: remote_rows(&hosts, &[]),
        hosts: Vec::new(),
    };
    let view = view_of(vec![target(1, None)]);
    let focused = remote
        .rows
        .iter()
        .find(|r| r.key.pid == 43)
        .unwrap()
        .key
        .clone();
    let mut json = view.json();
    switchboard::feed::combine(&mut json, &view, &remote, &Focus::Remote(focused));
    let flag = |pid: i64| {
        json["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["pid"] == pid)
            .unwrap()["focused"]
            .clone()
    };
    assert_eq!(flag(43), true);
    assert_eq!(flag(42), false);
}

#[test]
fn should_not_mark_a_remote_row_focused_when_the_focus_is_local_or_none() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let remote = RemoteView {
        revision: 1,
        rows: remote_rows(&hosts, &[]),
        hosts: Vec::new(),
    };
    let view = view_of(vec![target(1, None)]);
    let local = view.targets[0].key;
    for focus in [Focus::None, Focus::Local(local)] {
        let mut json = view.json();
        switchboard::feed::combine(&mut json, &view, &remote, &focus);
        let row = json["targets"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["pid"] == 42)
            .unwrap()
            .clone();
        assert_eq!(row["focused"], false, "{focus:?}");
    }
}

#[test]
fn should_not_mark_a_remote_row_focused_when_the_focus_names_another_host() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let remote = RemoteView {
        revision: 1,
        rows: remote_rows(&hosts, &[]),
        hosts: Vec::new(),
    };
    let view = view_of(vec![]);
    let mut other = remote.rows[0].key.clone();
    other.host = "beta".into();
    let mut json = view.json();
    switchboard::feed::combine(&mut json, &view, &remote, &Focus::Remote(other));
    assert_eq!(json["targets"][0]["focused"], false);
}

#[test]
fn should_add_the_remote_class_when_a_waybar_row_is_remote() {
    let hosts = hosts_with(vec![row(42, 100, 0)]);
    let remote = RemoteView {
        revision: 1,
        rows: remote_rows(&hosts, &[]),
        hosts: Vec::new(),
    };
    let focused = remote.rows[0].key.clone();
    let view = view_of(vec![]);
    let mut json = view.json();
    switchboard::feed::combine(&mut json, &view, &remote, &Focus::Remote(focused));
    let cells = switchboard::present::cells(
        &switchboard::present::Feed::from_json(&json),
        &Default::default(),
        0,
    );
    let slot: Value =
        serde_json::from_str(&switchboard::bar::format::waybar::slots(&cells, 1400.)[0]).unwrap();
    assert_eq!(slot["class"], json!(["unknown", "focused", "remote"]));
}

#[test]
fn should_hide_a_remote_nested_agent_when_its_parent_is_listed() {
    let mut nested = row(43, 100, 1);
    nested["parent"] = json!({"pid": 42, "starttime": 100, "boot": BOOT});
    let mut hosts = Hosts::new(&["server".to_owned()]);
    hosts.apply("server", line(1, vec![row(42, 100, 1), nested]), 1000);
    let remote = RemoteView {
        revision: 1,
        rows: remote_rows(&hosts, &[]),
        hosts: Vec::new(),
    };
    let view = view_of(vec![]);
    let mut json = view.json();
    switchboard::feed::combine(&mut json, &view, &remote, &Focus::None);
    assert_eq!(json["targets"].as_array().unwrap().len(), 2);
    let cells = switchboard::present::cells(
        &switchboard::present::Feed::from_json(&json),
        &Default::default(),
        0,
    );
    let pids: Vec<_> = cells.iter().map(|c| c.pid).collect();
    assert_eq!(pids, [Some(42)]);
}

#[test]
fn should_skip_a_remote_nested_agent_when_cycling() {
    let mut nested = row(43, 100, 3);
    nested["parent"] = json!({"pid": 42, "starttime": 100, "boot": BOOT});
    let hosts = hosts_with(vec![row(42, 100, 1), nested]);
    let remote = remote_rows(&hosts, &[]);
    let view = view_of(vec![target(1, None)]);
    let pick = |from: RowId, cmd: &str| {
        switchboard::nav::choose_any(&view, &remote, Some(&from), cmd, false)
    };
    assert_eq!(pick(local_id(1), "next"), Some(remote_id(42)));
    assert_eq!(pick(remote_id(42), "next"), Some(local_id(1)));
    assert_eq!(pick(local_id(1), "prev"), Some(remote_id(42)));
    assert_eq!(pick(local_id(1), "attention"), None);
    assert_eq!(
        switchboard::nav::choose_any(&view, &remote, Some(&local_id(1)), "next", true),
        None
    );
}

#[test]
fn should_drop_the_parent_when_a_remote_row_sends_a_malformed_one() {
    let parents = [
        json!("x"),
        json!(7),
        json!({"pid": 0, "starttime": 1, "boot": BOOT}),
        json!({"pid": 42, "boot": BOOT}),
        json!({"pid": 42, "starttime": 100, "boot": "zz"}),
    ];
    for parent in parents {
        let mut odd = row(43, 100, 1);
        odd["parent"] = parent.clone();
        let rows = rendered(&hosts_with(vec![odd]), &[], 1001);
        assert!(rows[0].json["parent"].is_null(), "{parent}");
    }
}

#[test]
fn should_leave_published_rows_alone_when_no_host_is_configured() {
    let view = view_of(vec![target(1, None)]);
    let mut json = view.json();
    let before = json["targets"].clone();
    switchboard::feed::combine(&mut json, &view, &RemoteView::default(), &Focus::None);
    assert_eq!(json["targets"], before);
    assert_eq!(json["version"], 10);
}

#[test]
fn should_use_the_host_selector_when_a_waybar_row_is_remote() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let rows = remote_rows(&hosts, &[]);
    let selector = switchboard::present::Row::from_json(&rows[0].json).selector;
    assert_eq!(selector, format!("host:alpha:boot:{BOOT}:pid:42:start:100"));
}

#[test]
fn should_not_trust_a_selector_field_when_the_row_is_not_remote() {
    let selector = switchboard::present::Row::from_json(
        &json!({"selector": "host:evil:x", "boot": BOOT, "pid": 1, "starttime": 2}),
    )
    .selector;
    assert_eq!(selector, format!("boot:{BOOT}:pid:1:start:2"));
}

#[test]
fn should_keep_the_suspended_flag_when_a_remote_row_is_suspended_over_a_status() {
    let mut suspended = row(42, 100, 3);
    suspended["suspended"] = json!(true);
    let rows = rendered(&hosts_with(vec![suspended]), &[], 1001);
    assert!(rows[0].suspended);
    assert_eq!(rows[0].status, 3);
    assert_eq!(rows[0].json["suspended"], true);
    assert_eq!(rows[0].json["status"], 3);
}

#[test]
fn should_not_flag_a_legacy_status_5_remote_row_when_it_carries_no_flag() {
    let rows = rendered(&hosts_with(vec![row(42, 100, 5)]), &[], 1001);
    assert!(!rows[0].suspended);
    assert_eq!(rows[0].json["suspended"], false);
    assert_eq!(rows[0].status, 5);
}

#[test]
fn should_not_flag_a_remote_row_when_the_flag_is_not_a_boolean() {
    for flag in [json!("true"), json!(1), json!(null)] {
        let mut odd = row(42, 100, 3);
        odd["suspended"] = flag;
        let rows = rendered(&hosts_with(vec![odd]), &[], 1001);
        assert!(!rows[0].suspended);
    }
}

#[test]
fn should_skip_a_suspended_remote_row_when_picking_attention() {
    let mut suspended = row(42, 100, 3);
    suspended["suspended"] = json!(true);
    let remote = remote_rows(&hosts_with(vec![suspended]), &[]);
    let view = view_of(vec![target(1, None)]);
    assert_eq!(
        switchboard::nav::choose_any(&view, &remote, Some(&local_id(1)), "attention", false),
        None
    );
    assert_eq!(
        switchboard::nav::choose_any(&view, &remote, Some(&local_id(1)), "next", false),
        Some(remote_id(42))
    );
    assert_eq!(
        switchboard::nav::choose_any(&view, &remote, Some(&local_id(1)), "next", true),
        None
    );
}

#[test]
fn should_keep_reattach_only_when_the_row_says_true() {
    let mut yes = row(1, 1, 1);
    yes["reattach"] = true.into();
    let mut text = row(2, 1, 1);
    text["reattach"] = "yes".into();
    let Line::Snapshot { snapshot, .. } = line(1, vec![yes, text, row(3, 1, 1)]) else {
        panic!()
    };
    let reattach: Vec<bool> = snapshot
        .rows
        .iter()
        .map(|r| r.fields["reattach"] == true)
        .collect();
    assert_eq!(reattach, [true, false, false]);
}

#[test]
fn should_bind_the_pane_when_the_value_names_the_host_alias() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let mut bindings = Bindings::default();
    let alias = format!("alpha:boot:{BOOT}:pid:42:start:100");
    let key = bindings.bind(&hosts, &alias, (7, 1, 3), 0).unwrap();
    assert_eq!(key.host, "alpha");
    assert_eq!(bindings.bound[&key], (7, 1, 3));
}

#[test]
fn should_not_bind_through_an_alias_when_the_session_lives_on_another_host() {
    let hosts = hosts_with(vec![row(42, 100, 1)]);
    let mut bindings = Bindings::default();
    let other = format!("beta:boot:{BOOT}:pid:42:start:100");
    assert_eq!(
        bindings.bind(&hosts, &other, (7, 1, 3), 0),
        Err(BindError::UnknownSession)
    );
}

#[test]
fn should_track_status_and_since_when_a_host_goes_down_and_up() {
    let mut hosts = Hosts::new(&["alpha".into(), "beta".into()]);
    let names: Vec<_> = hosts
        .statuses()
        .iter()
        .map(|s| (s.name.clone(), s.up))
        .collect();
    assert_eq!(
        names,
        [("alpha".to_owned(), false), ("beta".to_owned(), false)]
    );
    hosts.disconnected("alpha", "cannot resolve alpha", 100);
    hosts.disconnected("alpha", "cannot resolve alpha", 200);
    let status = &hosts.statuses()[0];
    assert_eq!(
        (status.up, status.reason.as_deref(), status.since),
        (false, Some("cannot resolve alpha"), 100)
    );
    hosts.disconnected("alpha", "other", 300);
    assert_eq!(hosts.statuses()[0].since, 300);
    hosts.apply(
        "alpha",
        Line::Heartbeat {
            hostname: None,
            forced: false,
        },
        400,
    );
    hosts.apply(
        "alpha",
        Line::Heartbeat {
            hostname: None,
            forced: false,
        },
        500,
    );
    let status = &hosts.statuses()[0];
    assert_eq!(
        (status.up, status.reason.clone(), status.since),
        (true, None, 400)
    );
    hosts.disconnected("alpha", "gone", 600);
    assert_eq!(hosts.statuses()[0].since, 600);
}

fn status(up: bool, reason: Option<&str>) -> switchboard::federation::HostStatus {
    switchboard::federation::HostStatus {
        name: "alpha".into(),
        up,
        reason: reason.map(str::to_owned),
        since: 0,
    }
}

#[test]
fn should_log_only_when_the_reason_changes_across_repeated_failures() {
    use switchboard::federation::transition_log as log;
    let first = log(&status(false, None), &status(false, Some("bad key")));
    assert_eq!(
        first.as_deref(),
        Some("switchboard: federation host alpha down: bad key")
    );
    assert_eq!(
        log(
            &status(false, Some("bad key")),
            &status(false, Some("bad key"))
        ),
        None
    );
    assert!(
        log(
            &status(false, Some("bad key")),
            &status(false, Some("refused"))
        )
        .is_some()
    );
    assert!(log(&status(true, None), &status(false, Some("bad key"))).is_some());
    assert_eq!(
        log(&status(false, Some("bad key")), &status(true, None)).as_deref(),
        Some("switchboard: federation host alpha up")
    );
    assert_eq!(log(&status(true, None), &status(true, None)), None);
    assert_eq!(log(&status(false, None), &status(true, None)), None);
}

#[test]
fn should_publish_hosts_when_there_are_no_remote_rows() {
    let view = view_of(vec![target(1, None)]);
    let remote = RemoteView {
        revision: 2,
        rows: Vec::new(),
        hosts: vec![
            switchboard::federation::HostStatus {
                name: "alpha".into(),
                up: false,
                reason: Some("cannot resolve alpha".into()),
                since: 55,
            },
            switchboard::federation::HostStatus {
                name: "beta".into(),
                up: true,
                reason: None,
                since: 66,
            },
        ],
    };
    let mut json = view.json();
    let before = json["targets"].clone();
    switchboard::feed::combine(&mut json, &view, &remote, &Focus::None);
    assert_eq!(json["targets"], before);
    assert_eq!(
        json["hosts"][0],
        json!({"name": "alpha", "up": false, "reason": "cannot resolve alpha", "since": 55})
    );
    assert_eq!(
        json["hosts"][1],
        json!({"name": "beta", "up": true, "reason": null, "since": 66})
    );
}

#[test]
fn should_read_forced_when_the_line_says_true_false_or_nothing() {
    let flag = |text: &str| match parse_line(text.as_bytes()).unwrap() {
        Line::Heartbeat { forced, .. } | Line::Snapshot { forced, .. } => forced,
    };
    assert!(flag(r#"{"v":2,"heartbeat":true,"forced":true}"#));
    assert!(!flag(r#"{"v":2,"heartbeat":true,"forced":false}"#));
    assert!(!flag(r#"{"v":2,"heartbeat":true}"#));
    let snapshot = |extra: &str| {
        format!(
            r#"{{"v":2,"version":1,"publisher_pid":9,"publisher_started":50,"publisher_boot":"b","targets":[]{extra}}}"#
        )
    };
    assert!(flag(&snapshot(r#","forced":true"#)));
    assert!(!flag(&snapshot("")));
    assert!(!flag(&snapshot(r#","forced":"yes""#)));
}
