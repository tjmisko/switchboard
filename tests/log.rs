use switchboard::{
    events::{Event, EventKind},
    log::Log,
    wire,
};
use std::{io::Write, path::PathBuf};

fn dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn recovery_repairs_only_incomplete_final_frame() {
    let dir = dir("tail");
    let (mut log, _) = Log::recover(&dir).unwrap();
    let event = Event {
        at: 1,
        kind: EventKind::Tick,
    };
    log.append(std::slice::from_ref(&event)).unwrap();
    drop(log);
    let path = std::fs::read_dir(&dir)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let original = std::fs::metadata(&path).unwrap().len();
    for tail in [vec![1, 2], vec![20, 0, 0, 0, 1, 4, 0]] {
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(&tail)
            .unwrap();
        let (mut log, _) = Log::recover(&dir).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), original);
        log.append(std::slice::from_ref(&event)).unwrap();
        drop(log);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(original)
            .unwrap();
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn replay_keeps_prior_day_open_roots_and_rejects_corruption() {
    let dir = dir("days");
    let process = switchboard::Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: switchboard::Harness::Claude,
        cwd: None,
        state: procfs::process::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
    };
    let record = wire::encode(&Event {
        at: 1,
        kind: EventKind::ProcessDetect(process),
    })
    .unwrap();
    let mut bytes = (record.len() as u32).to_le_bytes().to_vec();
    bytes.extend(record);
    let path = dir.join("2020-01-01.sblog");
    std::fs::write(&path, &bytes).unwrap();
    let (_, board) = Log::recover(&dir).unwrap();
    assert_eq!(board.agents().count(), 1);
    assert!(board.agents().next().unwrap().ended_at.is_none());
    bytes[4] = 255;
    std::fs::write(&path, bytes).unwrap();
    assert!(Log::recover(&dir).is_err());
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
}

#[test]
fn should_not_persist_placement_when_appending() {
    let dir = dir("placement");
    let (mut log, _) = Log::recover(&dir).unwrap();
    let placement = Event {
        at: 1,
        kind: EventKind::Placement(Default::default()),
    };
    log.append(std::slice::from_ref(&placement)).unwrap();
    assert!(wire::encode(&placement).is_err());
    let tick = Event {
        at: 2,
        kind: EventKind::Tick,
    };
    log.append(&[placement, tick]).unwrap();
    drop(log);
    let total: u64 = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len())
        .sum();
    let tick_len = wire::encode(&Event {
        at: 2,
        kind: EventKind::Tick,
    })
    .unwrap()
    .len() as u64
        + 4;
    assert_eq!(total, tick_len);
    std::fs::remove_dir_all(dir).unwrap();
}
