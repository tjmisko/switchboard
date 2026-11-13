use switchboard::{
    Harness, Process, Switchboard,
    config::Record,
    events::{Event, EventKind, Focus},
    history::{self, Edge, History, Message},
    journal,
    settled::Settled,
};
use std::{
    path::PathBuf,
    sync::mpsc::{Receiver, channel},
    time::{Duration, Instant},
};

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("switchboard-handle-{}-{name}", std::process::id()));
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
    }
}

fn detect(pid: i32, at: i64) -> Event {
    Event { at, kind: EventKind::ProcessDetect(process(pid)) }
}

fn observed() -> (History, Receiver<Message>) {
    let (sender, receiver) = channel();
    (History::detached(sender), receiver)
}

fn edges_sent(receiver: &Receiver<Message>) -> history::Edges {
    let mut sent = history::Edges::default();
    for message in receiver.try_iter() {
        if let Message::Settled(settled) = message {
            sent.activity.extend(settled.activity);
            sent.focus.extend(settled.focus);
        }
    }
    sent
}

fn stored_events(path: &std::path::Path, events: &[Event]) {
    let mut conn = history::open(path).unwrap();
    let entries: Vec<_> = events.iter().map(|e| (Some(process(1).process_key().into()), e.clone())).collect();
    journal::write(&mut conn, &entries).unwrap();
}

#[test]
fn should_start_with_an_empty_board_when_history_is_off() {
    let dir = temp("empty-board");
    let path = dir.join("history.sqlite");
    stored_events(&path, &[detect(1, 1_000)]);
    let (history, events) = History::open_at(&Record::Nothing, path);
    assert!(events.is_empty());
    assert!(!history.is_on());
    assert_eq!(journal::replay(events).agents().count(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_replay_the_stored_journal_when_history_is_on() {
    let dir = temp("replay");
    let path = dir.join("history.sqlite");
    stored_events(&path, &[detect(1, 1_000)]);
    let (history, events) = History::open_at(&Record::History, path);
    assert!(history.is_on());
    assert_eq!(journal::replay(events).agents().count(), 1);
    history.close();
    std::fs::remove_dir_all(dir).unwrap();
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
fn should_create_the_database_file_when_history_is_on() {
    let dir = temp("file");
    let path = dir.join("history.sqlite");
    let (history, _) = History::open_at(&Record::History, path.clone());
    history.close();
    assert!(path.exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn should_keep_applying_events_to_the_board_when_history_is_off() {
    let (mut history, _) = History::open_at(&Record::Nothing, PathBuf::from("/nonexistent/history.sqlite"));
    let mut board = Switchboard::new();
    assert!(history.apply(&mut board, detect(1, 1_000)));
    assert_eq!(board.agents().count(), 1);
}

#[test]
fn should_serve_no_edges_when_history_is_off() {
    let (mut history, _) = History::open_at(&Record::Nothing, PathBuf::from("/nonexistent/history.sqlite"));
    history.edge(10, Edge::Activity(true));
    history.edge(20, Edge::Focus(Focus::None));
    let edges = history.edges_around(0, 100);
    assert!(edges.activity.is_empty() && edges.focus.is_empty());
}

#[test]
fn should_drop_a_repeated_activity_edge_when_the_state_has_not_changed() {
    let (mut history, receiver) = observed();
    history.edge(10, Edge::Activity(true));
    history.edge(20, Edge::Activity(true));
    history.edge(30, Edge::Activity(false));
    assert_eq!(edges_sent(&receiver).activity, vec![(10, true), (30, false)]);
}

#[test]
fn should_drop_a_repeated_focus_edge_when_the_target_has_not_changed() {
    let (mut history, receiver) = observed();
    history.edge(10, Edge::Focus(Focus::None));
    history.edge(20, Edge::Focus(Focus::None));
    assert_eq!(edges_sent(&receiver).focus, vec![(10, Focus::None)]);
}

#[test]
fn should_serve_an_edge_not_yet_flushed_when_the_timeline_asks_for_its_window() {
    let (mut history, _receiver) = observed();
    history.edge(10, Edge::Activity(true));
    history.edge(20, Edge::Focus(Focus::None));
    let edges = history.edges_around(0, 100);
    assert_eq!(edges.activity, vec![(10, true)]);
    assert_eq!(edges.focus, vec![(20, Focus::None)]);
}

#[test]
fn should_hand_journal_entries_to_the_writer_when_a_batch_is_recorded() {
    let (mut history, receiver) = observed();
    let mut board = Switchboard::new();
    history.apply(&mut board, detect(1, 1_000));
    history.record(board.take_settled(), board.take_closed());
    let sent: Vec<_> = receiver.try_iter().collect();
    assert!(sent.iter().any(|m| matches!(m, Message::Journal(entries) if entries.len() == 1)));
    assert!(sent.iter().any(|m| matches!(m, Message::Settled(s) if !s.agents.is_empty())));
}

#[test]
fn should_hand_nothing_to_the_writer_when_a_batch_has_no_rows() {
    let (mut history, receiver) = observed();
    history.record(Settled::default(), Vec::new());
    assert_eq!(receiver.try_iter().count(), 0);
}

#[test]
fn should_turn_itself_off_when_the_writer_receiver_is_dropped() {
    let (mut history, receiver) = observed();
    drop(receiver);
    history.edge(10, Edge::Activity(true));
    assert!(!history.is_on());
    history.edge(20, Edge::Activity(false));
    assert!(history.edges_around(0, 100).activity.is_empty());
}

#[test]
fn should_flush_pending_rows_to_disk_when_the_handle_is_closed() {
    let dir = temp("close");
    let path = dir.join("history.sqlite");
    let (mut history, _) = History::open_at(&Record::History, path.clone());
    history.edge(10, Edge::Activity(true));
    history.close();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let stored = history::read_stored_file(&path, 0, 100);
        if stored.activity == vec![(10, true)] {
            break;
        }
        assert!(Instant::now() < deadline, "edge never reached disk");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_dir_all(dir).unwrap();
}
