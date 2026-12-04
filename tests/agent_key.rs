use switchboard::{
    Harness, Process, Switchboard,
    harness::Source,
    model::agents::AgentKey,
    model::events::{Event, EventKind},
    model::live::LiveView,
    process::{ProcessKey, watchable},
    report, wire,
};

const BOOT_SENTINEL: u128 = u128::MAX;
const PID_SENTINEL: i32 = i32::MAX;

fn old_key_bytes(pid: i32, starttime: u64, boot: u128) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(pid.to_le_bytes());
    out.extend(starttime.to_le_bytes());
    out.extend(boot.to_le_bytes());
    out
}

fn aider() -> Source {
    Source::parse("aider").unwrap()
}

fn process(pid: i32) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: 5,
        harness: Harness::Claude,
        cwd: None,
        state: switchboard::sys::ProcState::Running,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

fn datagram(session: &str, event: &str) -> Event {
    let text = format!(r#"{{"v":1,"source":"aider","session_id":"{session}","event":"{event}"}}"#);
    report::parse(text.as_bytes(), 1_000).unwrap()
}

fn expand(board: &mut Switchboard, heard: &mut report::Heard, event: Event, at: i64) {
    let EventKind::Provided(provided) = event.kind else {
        panic!("not a reported event");
    };
    for expanded in report::expand(board, heard, provided, at) {
        board.apply(expanded);
    }
}

#[test]
fn should_decode_a_stored_key_with_the_sentinel_boot_value_as_a_reported_agent() {
    let bytes = old_key_bytes(PID_SENTINEL, 1_234, BOOT_SENTINEL);
    let key = AgentKey::from_bytes(bytes.try_into().unwrap());
    assert_eq!(key, AgentKey::Reported { serial: 1_234 });
}

#[test]
fn should_decode_a_stored_key_with_a_real_boot_value_as_a_process_agent() {
    let bytes = old_key_bytes(42, 7, 9);
    let key = AgentKey::from_bytes(bytes.try_into().unwrap());
    assert_eq!(
        key,
        AgentKey::Process(ProcessKey {
            pid: 42,
            starttime: 7,
            boot: 9
        })
    );
}

#[test]
fn should_encode_a_reported_agent_s_key_to_the_bytes_the_previous_version_wrote() {
    let key = AgentKey::Reported { serial: 1_234 };
    assert_eq!(
        key.to_bytes().to_vec(),
        old_key_bytes(PID_SENTINEL, 1_234, BOOT_SENTINEL)
    );
}

#[test]
fn should_encode_a_process_agent_s_key_to_the_bytes_the_previous_version_wrote() {
    let key = AgentKey::Process(ProcessKey {
        pid: 42,
        starttime: 7,
        boot: 9,
    });
    assert_eq!(key.to_bytes().to_vec(), old_key_bytes(42, 7, 9));
}

#[test]
fn should_write_the_bytes_the_previous_version_wrote_when_a_reported_agent_is_detected() {
    let event = Event {
        at: 5,
        kind: EventKind::ReportedDetect {
            source: aider(),
            serial: 77,
            cwd: Some("/tmp/p".into()),
        },
    };
    let mut old = vec![1, 0];
    old.extend(5i64.to_le_bytes());
    old.extend(old_key_bytes(PID_SENTINEL, 77, BOOT_SENTINEL));
    old.extend(0i32.to_le_bytes());
    old.extend(0i32.to_le_bytes());
    old.push(3);
    old.push(switchboard::sys::ProcState::Sleeping.to_char() as u8);
    old.extend([1, 6, 0]);
    old.extend(b"/tmp/p");
    old.extend([2, 5, 0]);
    old.extend(b"aider");
    assert_eq!(wire::encode(&event).unwrap(), old);
}

#[test]
fn should_read_a_reported_agent_when_a_previous_version_journaled_its_synthetic_process() {
    let event = Event {
        at: 5,
        kind: EventKind::ReportedDetect {
            source: aider(),
            serial: 77,
            cwd: None,
        },
    };
    let decoded = wire::decode(&wire::encode(&event).unwrap()).unwrap();
    let EventKind::ReportedDetect {
        source,
        serial,
        cwd,
    } = decoded.kind
    else {
        panic!("expected a reported detect");
    };
    assert_eq!((source, serial, cwd), (aider(), 77, None));
}

#[test]
fn should_read_a_reported_end_when_a_previous_version_journaled_its_synthetic_death() {
    let mut old = vec![1, 1];
    old.extend(9i64.to_le_bytes());
    old.extend(old_key_bytes(PID_SENTINEL, 77, BOOT_SENTINEL));
    let decoded = wire::decode(&old).unwrap();
    assert!(matches!(
        decoded.kind,
        EventKind::ReportedEnd { serial: 77 }
    ));
    assert_eq!(wire::encode(&decoded).unwrap(), old);
}

#[test]
fn should_give_an_agent_the_key_of_its_host_when_it_is_created() {
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process(10)),
    });
    board.apply(Event {
        at: 2,
        kind: EventKind::ReportedDetect {
            source: aider(),
            serial: 3,
            cwd: None,
        },
    });
    let keys: Vec<_> = board.agents().map(|a| a.key()).collect();
    assert_eq!(
        keys,
        [
            AgentKey::Process(ProcessKey {
                pid: 10,
                starttime: 1,
                boot: 1
            }),
            AgentKey::Reported { serial: 3 }
        ]
    );
    let process_holders: Vec<_> = board.agents().map(|a| a.process().is_some()).collect();
    assert_eq!(process_holders, [true, false]);
}

#[test]
fn should_end_a_process_agent_when_its_process_exits() {
    let mut board = Switchboard::new();
    let p = process(10);
    let key = p.process_key();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(p),
    });
    board.apply(Event {
        at: 2,
        kind: EventKind::ProcessDeath(key),
    });
    assert_eq!(board.agents().next().unwrap().ended_at, Some(2));
}

#[test]
fn should_end_a_reported_agent_when_its_reports_stop() {
    let mut board = Switchboard::new();
    let mut heard = report::Heard::new();
    expand(&mut board, &mut heard, datagram("a", "RunStart"), 1_000);
    assert!(board.agents().next().unwrap().key().reported());
    for end in report::stale(&board, &mut heard, 1_000 + report::REPORT_SILENT_MS + 1) {
        board.apply(end);
    }
    assert_eq!(board.agents().next().unwrap().ended_at, Some(1_000));
}

#[test]
fn should_keep_a_reported_agent_when_it_reports_within_the_timeout() {
    let mut board = Switchboard::new();
    let mut heard = report::Heard::new();
    expand(&mut board, &mut heard, datagram("a", "RunStart"), 1_000);
    assert!(report::stale(&board, &mut heard, 1_000 + report::REPORT_SILENT_MS).is_empty());
}

#[test]
fn should_end_a_reported_agent_when_a_session_end_arrives() {
    let mut board = Switchboard::new();
    let mut heard = report::Heard::new();
    expand(&mut board, &mut heard, datagram("a", "RunStart"), 1_000);
    expand(&mut board, &mut heard, datagram("a", "SessionEnd"), 2_000);
    assert_eq!(board.agents().next().unwrap().ended_at, Some(2_000));
}

#[test]
fn should_never_open_an_exit_watch_for_a_reported_agent() {
    let mut board = Switchboard::new();
    let mut heard = report::Heard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process(10)),
    });
    expand(&mut board, &mut heard, datagram("a", "RunStart"), 1_000);
    let view = LiveView::new(&board, 1, 1_000);
    assert_eq!(view.targets.len(), 2);
    let watched = watchable(&view.targets);
    assert_eq!(
        watched,
        [ProcessKey {
            pid: 10,
            starttime: 1,
            boot: 1
        }]
    );
}

#[test]
fn should_omit_pid_starttime_and_boot_from_live_json_when_an_agent_is_reported() {
    let mut board = Switchboard::new();
    let mut heard = report::Heard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(process(10)),
    });
    expand(&mut board, &mut heard, datagram("a", "RunStart"), 1_000);
    let json = LiveView::new(&board, 1, 1_000).json();
    let rows = json["targets"].as_array().unwrap();
    let reported = rows.iter().find(|r| r["agent"] == "aider").unwrap();
    assert!(
        reported["pid"].is_null() && reported["starttime"].is_null() && reported["boot"].is_null()
    );
    assert!(reported["serial"].is_u64());
    let local = rows.iter().find(|r| r["agent"] == "claude").unwrap();
    assert_eq!(local["pid"], 10);
}
