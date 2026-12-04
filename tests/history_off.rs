mod common;

use std::{path::PathBuf, time::Duration};
use switchboard::{
    Harness, Process, Switchboard,
    config::Record,
    history::{Edge, History},
    model::events::{Event, EventKind, Focus},
};

fn temp(name: &str) -> PathBuf {
    let dir = common::scratch(format!("switchboard-off-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn process(pid: i32) -> Process {
    Process {
        pid,
        ppid: 1,
        tty: pid,
        harness: Harness::Pi,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 1,
        boot: 1,
        parent: None,
    }
}

fn detect(pid: i32, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::ProcessDetect(process(pid)),
    }
}

#[test]
fn should_not_create_the_database_file_when_history_is_off() {
    let dir = temp("no-file");
    let path = dir.join("history.sqlite");
    let (mut history, _) = History::open_at(&Record::Nothing, path.clone());
    let mut board = Switchboard::new();
    history.apply(&mut board, detect(1, 1_000));
    history.edge(1_000, Edge::Activity(true));
    history.record(board.take_settled(), board.take_closed());
    history.close();
    std::thread::sleep(Duration::from_millis(300));
    assert!(!path.exists());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_keep_applying_events_to_the_board_when_history_is_off() {
    let (mut history, _) = History::open_at(
        &Record::Nothing,
        PathBuf::from("/nonexistent/history.sqlite"),
    );
    let mut board = Switchboard::new();
    assert!(history.apply(&mut board, detect(1, 1_000)));
    assert_eq!(board.agents().count(), 1);
}

#[test]
fn should_serve_no_edges_when_history_is_off() {
    let (mut history, _) = History::open_at(
        &Record::Nothing,
        PathBuf::from("/nonexistent/history.sqlite"),
    );
    history.edge(10, Edge::Activity(true));
    history.edge(20, Edge::Focus(Focus::None));
    let edges = history.edges_around(0, 100);
    assert!(edges.activity.is_empty() && edges.focus.is_empty());
}
