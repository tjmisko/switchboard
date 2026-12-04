mod common;

use switchboard::model::events::{
    Action, Descendant, Event, EventKind, Hook, SourceTask, TaskDeclared, TreeDiff,
};
use switchboard::model::live::LiveView;
use switchboard::model::status::Status;
use switchboard::model::tasks::{Classifier, ProcessOrigin, Role, ServiceState, TaskId, TaskKind};
use switchboard::view::{History, Window, envelope};
use switchboard::{Harness, Process, Switchboard, explain, process::ProcessKey, task_source, wire};

const AGENT: i32 = 42;

fn key(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: 1,
        boot: 1,
    }
}

fn board() -> Switchboard {
    common::default_config();
    let mut board = Switchboard::new();
    board.apply(Event {
        at: 1,
        kind: EventKind::ProcessDetect(Process {
            pid: AGENT,
            ppid: 1,
            tty: 1,
            harness: Harness::Claude,
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 1,
            boot: 1,
            parent: None,
        }),
    });
    board
}

fn run(action: Action, at: i64) -> Event {
    Event {
        at,
        kind: EventKind::Hook(Hook {
            key: Some(key(AGENT).into()),
            session: "s".into(),
            writer: String::new(),
            correlation: None,
            action,
            user_input: false,
            label: None,
            tool: None,
            hint: false,
            model: None,
            provider: None,
            agent_type: None,
        }),
    }
}

fn idle_board() -> Switchboard {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    board.apply(run(Action::RunEnd, 20));
    board
}

fn entry(id: &str, session: &str, state: ServiceState) -> SourceTask {
    SourceTask {
        id: id.into(),
        name: "dev".into(),
        session: Some(session.into()),
        agent_pid: None,
        role: Role::Service,
        command: Some("npm run dev".into()),
        start: 15,
        port: Some(5173),
        state,
    }
}

fn listed(board: &mut Switchboard, tasks: Vec<SourceTask>, at: i64) -> bool {
    listed_by(board, "queue", tasks, at)
}

fn listed_by(board: &mut Switchboard, source: &str, tasks: Vec<SourceTask>, at: i64) -> bool {
    board.apply(Event {
        at,
        kind: EventKind::SourceTasks {
            source: source.into(),
            tasks,
        },
    })
}

fn sources(board: &Switchboard) -> Vec<String> {
    let held = board.agents().next().unwrap().spans.services();
    held.iter()
        .map(|held| held.service.as_ref().unwrap().source.clone())
        .collect()
}

fn status(board: &Switchboard) -> Status {
    board.agents().next().unwrap().spans.status()
}

fn services(board: &Switchboard) -> usize {
    board.agents().next().unwrap().spans.services().len()
}

fn file(tasks: &str) -> String {
    format!(r#"{{"v":1,"available":true,"host":"h","tasks":[{tasks}]}}"#)
}

fn json_entry(id: &str, session: &str, state: &str) -> String {
    format!(
        r#"{{"id":"{id}","name":"dev","session":{session},"agent_pid":1,"harness":"claude-code","worktree":"/w","command":"npm run dev","pid":9,"start":15,"port":5173,"state":"{state}","restarts":0}}"#
    )
}

#[test]
fn should_declare_a_service_when_tasks_json_lists_one_for_a_live_session() {
    let mut board = idle_board();
    assert!(listed(
        &mut board,
        vec![entry("t-1", "s", ServiceState::Ready)],
        30
    ));
    let held = board.agents().next().unwrap().spans.services();
    assert_eq!(held.len(), 1);
    let service = held[0].service.as_ref().unwrap();
    assert_eq!(
        (service.name.as_str(), service.port, service.state),
        ("dev", Some(5173), ServiceState::Ready)
    );
    assert_eq!(held[0].command.as_deref(), Some("npm run dev"));
    let row = LiveView::new(&board, 1, 40).json()["targets"][0]["services"][0].clone();
    assert_eq!(row["name"], "dev");
    assert_eq!(row["port"], 5173);
    assert_eq!(row["state"], "ready");
    assert_eq!(row["source"], "queue");
    let report = explain::report_tasks(board.agents().next().unwrap(), &Classifier::default(), 40);
    assert!(report.contains("source queue dev ready"), "{report}");
    let history = History {
        version: 1,
        generated_at: 40,
        agents: board.agents().cloned().collect(),
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    };
    let window = Window {
        day: "test".into(),
        start: 0,
        end: 100,
    };
    let chip = envelope(history, &window)["lanes"][0]["services"][0].clone();
    assert_eq!(chip["source"], "queue");
}

#[test]
fn should_keep_one_sources_services_when_another_source_lists_none() {
    let mut board = idle_board();
    listed_by(
        &mut board,
        "queue",
        vec![entry("t-1", "s", ServiceState::Ready)],
        30,
    );
    assert!(!listed_by(&mut board, "compose", vec![], 40));
    assert_eq!(sources(&board), ["queue"]);
    listed_by(
        &mut board,
        "compose",
        vec![entry("t-1", "s", ServiceState::Ready)],
        50,
    );
    assert_eq!(sources(&board), ["queue", "compose"]);
    assert!(listed_by(&mut board, "queue", vec![], 60));
    assert_eq!(sources(&board), ["compose"]);
}

#[test]
fn should_end_the_service_when_the_entry_leaves_the_file() {
    let mut board = idle_board();
    listed(&mut board, vec![entry("t-1", "s", ServiceState::Ready)], 30);
    assert_eq!(services(&board), 1);
    assert!(listed(&mut board, vec![], 40));
    assert_eq!(services(&board), 0);
}

#[test]
fn should_end_the_service_when_the_state_is_exited_or_failed() {
    for over in [ServiceState::Exited, ServiceState::Failed] {
        let mut board = idle_board();
        listed(&mut board, vec![entry("t-1", "s", ServiceState::Ready)], 30);
        assert!(listed(&mut board, vec![entry("t-1", "s", over)], 40));
        assert_eq!(services(&board), 0);
        assert!(!listed(&mut board, vec![entry("t-1", "s", over)], 50));
    }
}

#[test]
fn should_ignore_entries_for_unknown_sessions() {
    let mut board = idle_board();
    assert!(!listed(
        &mut board,
        vec![entry("t-1", "other", ServiceState::Ready)],
        30
    ));
    assert_eq!(services(&board), 0);
}

#[test]
fn should_update_the_service_when_its_state_changes() {
    let mut board = idle_board();
    listed(
        &mut board,
        vec![entry("t-1", "s", ServiceState::Starting)],
        30,
    );
    assert!(listed(
        &mut board,
        vec![entry("t-1", "s", ServiceState::Ready)],
        40
    ));
    let held = board.agents().next().unwrap().spans.services();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].service.as_ref().unwrap().state, ServiceState::Ready);
}

#[test]
fn should_keep_the_service_past_two_hours_when_the_entry_stays_in_the_file() {
    let mut board = idle_board();
    listed(&mut board, vec![entry("t-1", "s", ServiceState::Ready)], 30);
    board.apply(Event {
        at: 3 * 60 * 60 * 1000,
        kind: EventKind::Tick,
    });
    assert_eq!(services(&board), 1);
}

#[test]
fn should_stay_idle_when_a_listed_service_is_the_only_task_between_turns() {
    let mut board = idle_board();
    listed(&mut board, vec![entry("t-1", "s", ServiceState::Ready)], 30);
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_stay_working_when_a_service_is_listed_during_a_turn() {
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    listed(&mut board, vec![entry("t-1", "s", ServiceState::Ready)], 12);
    assert_eq!(status(&board), Status::Working);
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_stay_working_when_a_source_lists_a_work_task_during_a_turn() {
    let work = || SourceTask {
        role: Role::Work,
        ..entry("t-1", "s", ServiceState::Ready)
    };
    let mut board = board();
    board.apply(run(Action::RunStart, 10));
    listed(&mut board, vec![work()], 12);
    assert_eq!(status(&board), Status::Working);
    board.apply(run(Action::RunEnd, 20));
    assert_eq!(status(&board), Status::Waiting);
    assert_eq!(services(&board), 0);
    listed(&mut board, vec![entry("t-1", "s", ServiceState::Ready)], 30);
    assert_eq!(status(&board), Status::Idle);
    listed(&mut board, vec![work()], 40);
    assert_eq!(status(&board), Status::Waiting);
    assert!(listed(&mut board, vec![], 50));
    assert_eq!(status(&board), Status::Idle);
}

#[test]
fn should_join_a_task_by_agent_pid_when_it_has_no_session() {
    let by_pid = |pid| SourceTask {
        session: None,
        agent_pid: Some(pid),
        ..entry("t-1", "s", ServiceState::Ready)
    };
    let mut board = board();
    assert!(board.agents().next().unwrap().session.is_none());
    assert!(!listed(&mut board, vec![by_pid(AGENT + 1)], 5));
    assert_eq!(services(&board), 0);
    assert!(listed(&mut board, vec![by_pid(AGENT)], 6));
    assert_eq!(services(&board), 1);
    board.apply(run(Action::RunStart, 10));
    board.apply(run(Action::RunEnd, 20));
    listed(&mut board, vec![by_pid(AGENT)], 30);
    assert_eq!(services(&board), 1);
    let neither = SourceTask {
        agent_pid: None,
        ..by_pid(AGENT)
    };
    assert!(listed(&mut board, vec![neither], 40));
    assert_eq!(services(&board), 0);
    let other_session = SourceTask {
        session: Some("other".into()),
        ..by_pid(AGENT)
    };
    assert!(!listed(&mut board, vec![other_session], 50));
    assert_eq!(services(&board), 0);
}

#[test]
fn should_read_role_and_agent_pid_when_an_entry_gives_them() {
    let shipped = json_entry("t-1", r#""s""#, "ready");
    let work = shipped.replace(r#""state""#, r#""role":"work","state""#);
    let bad = shipped.replace(r#""state""#, r#""role":"job","state""#);
    let by_pid =
        json_entry("t-2", "null", "ready").replace(r#""agent_pid":1"#, r#""agent_pid":42"#);
    let text = file(&format!("{shipped},{work},{bad},{by_pid}"));
    let tasks = task_source::parse(text.as_bytes()).unwrap();
    assert_eq!(tasks.len(), 3);
    assert_eq!(tasks[0].role, Role::Service);
    assert_eq!(tasks[0].session.as_deref(), Some("s"));
    assert_eq!(tasks[1].role, Role::Work);
    assert_eq!(
        (tasks[2].session.as_deref(), tasks[2].agent_pid),
        (None, Some(42))
    );
}

#[test]
fn should_drop_declared_services_when_the_source_reports_unavailable() {
    let mut board = idle_board();
    board.apply(Event {
        at: 25,
        kind: EventKind::TaskStarted(TaskDeclared {
            key: None,
            session: "s".into(),
            id: TaskId::Harness("b1".into()),
            kind: TaskKind::Process,
            command: Some("cargo test".into()),
            role: None,
            start: 25,
        }),
    });
    assert_eq!(status(&board), Status::Waiting);
    listed(&mut board, vec![entry("t-1", "s", ServiceState::Ready)], 30);
    assert_eq!(services(&board), 1);
    let none = task_source::parse(br#"{"v":1,"available":false,"host":"h","tasks":[]}"#).unwrap();
    assert!(none.is_empty());
    listed(&mut board, none, 40);
    assert_eq!(services(&board), 0);
    assert_eq!(status(&board), Status::Waiting);
}

#[test]
fn should_keep_observed_tasks_when_the_source_file_goes_away() {
    let mut board = idle_board();
    listed(&mut board, vec![entry("t-1", "s", ServiceState::Ready)], 30);
    board.apply(Event {
        at: 31,
        kind: EventKind::ProcessTreeObserved(TreeDiff {
            harness: key(AGENT),
            full: false,
            more: false,
            started: vec![Descendant {
                key: key(77),
                ppid: AGENT,
                start: 31,
                command: Some("python3 -m http.server 8000".into()),
                origin: ProcessOrigin::Tool,
                listening: true,
            }],
            ended: vec![],
            listening: vec![],
        }),
    });
    listed(&mut board, vec![], 40);
    let report = explain::report_tasks(board.agents().next().unwrap(), &Classifier::default(), 50);
    assert!(report.contains("python3 -m http.server 8000"), "{report}");
    assert!(report.contains("ended Withdrawn"), "{report}");
}

#[test]
fn should_parse_a_file_in_the_shipped_shape() {
    let text = file(&json_entry("t-1", r#""s""#, "ready"));
    let tasks = task_source::parse(text.as_bytes()).unwrap();
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, "t-1");
    assert_eq!(tasks[0].session.as_deref(), Some("s"));
    assert_eq!(tasks[0].port, Some(5173));
    assert_eq!(tasks[0].start, 15);
    assert_eq!(tasks[0].state, ServiceState::Ready);
}

#[test]
fn should_ignore_an_entry_when_it_has_no_session_and_no_agent_pid() {
    let text = file(&format!(
        "{},{},{}",
        json_entry("t-1", "null", "ready").replace(r#""agent_pid":1,"#, ""),
        json_entry("t-3", r#""a b""#, "ready"),
        json_entry("t-2", r#""s""#, "ready")
    ));
    let tasks = task_source::parse(text.as_bytes()).unwrap();
    assert_eq!(
        tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
        ["t-2"]
    );
}

#[test]
fn should_ignore_an_entry_when_the_state_is_unknown() {
    let text = file(&json_entry("t-1", r#""s""#, "paused"));
    assert!(task_source::parse(text.as_bytes()).unwrap().is_empty());
}

#[test]
fn should_ignore_the_file_when_the_version_is_not_one() {
    let text = file(&json_entry("t-1", r#""s""#, "ready")).replace(r#""v":1"#, r#""v":2"#);
    assert!(task_source::parse(text.as_bytes()).is_none());
    assert!(task_source::parse(br#"{"available":true,"tasks":[]}"#).is_none());
}

#[test]
fn should_ignore_the_file_when_it_is_malformed() {
    assert!(task_source::parse(b"{\"v\":1,\"tasks\":[").is_none());
    assert!(task_source::parse(b"[]").is_none());
    assert!(task_source::parse(br#"{"v":1,"available":true,"tasks":{}}"#).is_none());
}

#[test]
fn should_ignore_the_file_when_it_is_over_256_kb() {
    let pad = " ".repeat(task_source::MAX_BYTES as usize);
    let text = format!(
        r#"{{"v":1,"available":true,"tasks":[{}]{pad}}}"#,
        json_entry("t-1", r#""s""#, "ready")
    );
    assert!(task_source::parse(text.as_bytes()).is_none());
}

#[test]
fn should_redact_secrets_when_the_command_carries_a_token() {
    let text =
        file(&json_entry("t-1", r#""s""#, "ready").replace("npm run dev", "serve --token=hunter2"));
    let tasks = task_source::parse(text.as_bytes()).unwrap();
    assert!(!tasks[0].command.as_deref().unwrap().contains("hunter2"));
}

#[test]
fn should_not_journal_a_source_event() {
    let event = Event {
        at: 1,
        kind: EventKind::SourceTasks {
            source: "queue".into(),
            tasks: vec![],
        },
    };
    assert!(!switchboard::journal::kept(&event.kind));
    assert!(wire::encode(&event).is_err());
}

fn fresh(name: &str) -> std::path::PathBuf {
    let dir = common::scratch(format!(
        "switchboard-task-source-{}-{name}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join("tasks.json")
}

async fn next(inbox: &mut tokio::sync::mpsc::Receiver<Event>) -> Option<Vec<SourceTask>> {
    match tokio::time::timeout(std::time::Duration::from_millis(400), inbox.recv()).await {
        Ok(Some(Event {
            kind: EventKind::SourceTasks { source, tasks },
            ..
        })) => {
            assert_eq!(source, "queue");
            Some(tasks)
        }
        _ => None,
    }
}

#[tokio::test]
async fn should_withdraw_a_sources_tasks_when_its_file_is_missing() {
    let path = fresh("withdrawn");
    std::fs::write(&path, file(&json_entry("t-1", r#""s""#, "ready"))).unwrap();
    let mut board = idle_board();
    listed_by(
        &mut board,
        "compose",
        vec![entry("t-1", "s", ServiceState::Ready)],
        30,
    );
    let (events, mut inbox) = tokio::sync::mpsc::channel(8);
    let watcher = tokio::spawn(task_source::run(
        "queue".into(),
        path.clone(),
        events,
        std::time::Duration::from_millis(20),
    ));
    listed(&mut board, next(&mut inbox).await.unwrap(), 40);
    assert_eq!(sources(&board), ["compose", "queue"]);
    std::fs::remove_file(&path).unwrap();
    assert!(listed(&mut board, next(&mut inbox).await.unwrap(), 50));
    assert_eq!(sources(&board), ["compose"]);
    watcher.abort();
}

#[test]
fn should_read_each_tasks_line_when_the_config_names_sources() {
    let text = "tasks queue /run/user/1000/queue/tasks.json\ntasks compose  /srv/my stack/tasks.json # two\n";
    let got = switchboard::config::resolve_task_sources(Some(text)).unwrap();
    let want = [
        ("queue", "/run/user/1000/queue/tasks.json"),
        ("compose", "/srv/my stack/tasks.json"),
    ];
    assert_eq!(got.len(), want.len());
    for ((name, path), (want_name, want_path)) in got.iter().zip(want) {
        assert_eq!(
            (name.as_str(), path.to_str().unwrap()),
            (want_name, want_path)
        );
    }
}

#[test]
fn should_read_no_sources_when_the_config_has_no_tasks_line() {
    assert!(
        switchboard::config::resolve_task_sources(None)
            .unwrap()
            .is_empty()
    );
    assert!(
        switchboard::config::resolve_task_sources(Some("record nothing\n"))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn should_reject_a_tasks_line_when_the_name_or_path_is_bad() {
    for text in [
        "tasks\n",
        "tasks queue\n",
        "tasks queue tasks.json\n",
        "tasks Queue /t.json\n",
        "tasks a:b /t.json\n",
        "tasks claude /t.json\n",
        "tasks /t.json\n",
    ] {
        let error = switchboard::config::resolve_task_sources(Some(text))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("line 1: tasks needs a source name and an absolute path"),
            "{text}: {error}"
        );
    }
    let twice = "tasks queue /a.json\ntasks queue /b.json\n";
    let error = switchboard::config::resolve_task_sources(Some(twice))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("line 2: tasks queue is set twice"),
        "{error}"
    );
}

#[tokio::test]
async fn should_change_nothing_when_the_file_is_absent() {
    let path = fresh("absent");
    let (events, mut inbox) = tokio::sync::mpsc::channel(8);
    let watcher = tokio::spawn(task_source::run(
        "queue".into(),
        path,
        events,
        std::time::Duration::from_millis(20),
    ));
    assert!(next(&mut inbox).await.is_none());
    watcher.abort();
}

#[tokio::test]
async fn should_pick_the_file_up_when_it_appears_after_the_daemon_started() {
    let path = fresh("late");
    let (events, mut inbox) = tokio::sync::mpsc::channel(8);
    let watcher = tokio::spawn(task_source::run(
        "queue".into(),
        path.clone(),
        events,
        std::time::Duration::from_millis(20),
    ));
    assert!(next(&mut inbox).await.is_none());
    std::fs::write(&path, file(&json_entry("t-1", r#""s""#, "ready"))).unwrap();
    let tasks = next(&mut inbox).await.expect("an event for the new file");
    assert_eq!(tasks.len(), 1);
    watcher.abort();
}

#[tokio::test]
async fn should_send_an_empty_list_when_the_file_is_removed() {
    let path = fresh("removed");
    std::fs::write(&path, file(&json_entry("t-1", r#""s""#, "ready"))).unwrap();
    let (events, mut inbox) = tokio::sync::mpsc::channel(8);
    let watcher = tokio::spawn(task_source::run(
        "queue".into(),
        path.clone(),
        events,
        std::time::Duration::from_millis(20),
    ));
    assert_eq!(next(&mut inbox).await.unwrap().len(), 1);
    std::fs::remove_file(&path).unwrap();
    assert!(next(&mut inbox).await.unwrap().is_empty());
    assert!(next(&mut inbox).await.is_none());
    watcher.abort();
}

#[tokio::test]
async fn should_keep_the_last_list_when_the_file_becomes_malformed() {
    let path = fresh("malformed");
    std::fs::write(&path, file(&json_entry("t-1", r#""s""#, "ready"))).unwrap();
    let (events, mut inbox) = tokio::sync::mpsc::channel(8);
    let watcher = tokio::spawn(task_source::run(
        "queue".into(),
        path.clone(),
        events,
        std::time::Duration::from_millis(20),
    ));
    assert_eq!(next(&mut inbox).await.unwrap().len(), 1);
    std::fs::write(&path, "{\"v\":1,").unwrap();
    assert!(next(&mut inbox).await.is_none());
    watcher.abort();
}
