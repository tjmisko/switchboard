mod common;

use switchboard::{
    Harness, Process, explain,
    model::agents::Agent,
    model::events::{Action, Descendant, Hook, TaskDeclared, TreeDiff},
    model::ingest::Query,
    model::spans::Spans,
    model::tasks::{Classifier, ProcessOrigin, TaskId, TaskKind},
    process::ProcessKey,
    view::History,
};

fn hook(action: Action) -> Hook {
    Hook {
        key: None,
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
    }
}

fn agent(harness: Harness) -> Agent {
    let mut agent = Agent::new(
        Process {
            pid: 42,
            ppid: 1,
            tty: 1,
            harness,
            cwd: Some("/work/demo".into()),
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 1,
            boot: 1,
            parent: None,
        },
        0,
    );
    agent.session = Some("s".into());
    agent
}

fn pk(pid: i32) -> ProcessKey {
    ProcessKey {
        pid,
        starttime: pid as u64,
        boot: 1,
    }
}

fn declared(id: &str, command: &str, start: i64) -> TaskDeclared {
    TaskDeclared {
        key: None,
        session: "s".into(),
        id: TaskId::Harness(id.into()),
        kind: TaskKind::Process,
        command: Some(command.into()),
        role: None,
        start,
    }
}

fn descendant(
    pid: i32,
    start: i64,
    command: &str,
    origin: ProcessOrigin,
    listening: bool,
) -> Descendant {
    Descendant {
        key: pk(pid),
        ppid: 42,
        start,
        command: Some(command.into()),
        origin,
        listening,
    }
}

fn observe(spans: &mut Spans, started: Vec<Descendant>, at: i64) {
    let diff = TreeDiff {
        harness: pk(42),
        full: false,
        more: false,
        started,
        ended: Vec::new(),
        listening: Vec::new(),
    };
    spans.tasks.observed(&diff, at);
}

fn between_turns_with(spans: &mut Spans, command: &str) {
    spans.apply(&hook(Action::RunStart), 1000);
    spans.tasks.declared(&declared("b1", command, 1500));
    spans.apply(&hook(Action::RunEnd), 2000);
}

#[test]
fn should_print_the_same_header_as_explain_when_explaining_tasks() {
    let agent = agent(Harness::Claude);
    let report = explain::report(&agent, 10);
    let tasks = explain::report_tasks(&agent, &Classifier::default(), 10);
    let header: Vec<_> = report.lines().take(2).collect();
    assert_eq!(tasks.lines().take(2).collect::<Vec<_>>(), header);
    assert_eq!(
        tasks.lines().nth(2),
        Some("candidate: Idle decided by no open task")
    );
}

#[test]
fn should_print_service_by_listening_when_the_bound_process_listens() {
    let mut agent = agent(Harness::Claude);
    agent.spans.apply(&hook(Action::RunStart), 1000);
    agent
        .spans
        .tasks
        .declared(&declared("b1", "./serve-it", 1500));
    observe(
        &mut agent.spans,
        vec![descendant(
            100,
            1600,
            "./serve-it",
            ProcessOrigin::Runner,
            true,
        )],
        1700,
    );
    agent.spans.apply(&hook(Action::RunEnd), 2000);
    let text = explain::report_tasks(&agent, &Classifier::default(), 4000);
    assert!(
        text.contains(
            "  b1 Process Both pid 100 open 2s  role Service by Listening  \"./serve-it\"\n"
        ),
        "{text}"
    );
    assert!(
        text.contains("candidate: Idle decided by no open work task\n"),
        "{text}"
    );
    assert!(!text.contains("observed:"), "{text}");
}

#[test]
fn should_print_work_by_override_when_a_config_work_line_matches() {
    let mut agent = agent(Harness::Claude);
    between_turns_with(&mut agent.spans, "npm run dev");
    let classifier = Classifier {
        server: Vec::new(),
        work: vec!["npm run dev".into()],
    };
    let text = explain::report_tasks(&agent, &classifier, 4000);
    assert!(text.contains("role Work by Override"), "{text}");
    let text = explain::report_tasks(&agent, &Classifier::default(), 4000);
    assert!(text.contains("role Service by Classifier"), "{text}");
}

#[test]
fn should_print_candidate_waiting_when_a_claude_session_has_an_open_work_task_between_turns() {
    let mut agent = agent(Harness::Claude);
    between_turns_with(&mut agent.spans, "cargo build");
    let text = explain::report_tasks(&agent, &Classifier::default(), 4000);
    assert!(
        text.contains("candidate: Waiting decided by work task b1, role by Default\n"),
        "{text}"
    );
    assert!(
        text.contains("  b1 Process Declared open 2s  role Work by Default  \"cargo build\"\n"),
        "{text}"
    );
}

#[test]
fn should_print_candidate_idle_when_a_pi_session_has_an_open_work_task_between_turns() {
    let mut agent = agent(Harness::Pi);
    between_turns_with(&mut agent.spans, "cargo build");
    let text = explain::report_tasks(&agent, &Classifier::default(), 4000);
    assert!(text.starts_with("pid 42 pi "), "{text}");
    assert!(
        text.contains("candidate: Idle decided by harness does not wake, work task b1\n"),
        "{text}"
    );
    assert!(text.contains("role Work by Default"), "{text}");
}

#[test]
fn should_print_candidate_working_when_a_turn_is_open() {
    let mut agent = agent(Harness::Claude);
    agent.spans.apply(&hook(Action::RunStart), 1000);
    let text = explain::report_tasks(&agent, &Classifier::default(), 4000);
    assert!(
        text.contains("candidate: Working decided by turn\n"),
        "{text}"
    );
}

#[test]
fn should_list_a_direct_child_as_infrastructure_when_explaining_tasks() {
    let mut agent = agent(Harness::Claude);
    agent.spans.apply(&hook(Action::RunStart), 1000);
    observe(
        &mut agent.spans,
        vec![descendant(
            200,
            1100,
            "rust-analyzer",
            ProcessOrigin::Direct,
            false,
        )],
        1200,
    );
    let text = explain::report_tasks(&agent, &Classifier::default(), 4000);
    assert!(
        text.ends_with("observed:\n  pid 200 infrastructure Direct  \"rust-analyzer\"\n"),
        "{text}"
    );
}

#[test]
fn should_list_a_tool_process_in_turn_when_explaining_tasks() {
    let mut agent = agent(Harness::Claude);
    agent.spans.apply(&hook(Action::RunStart), 1000);
    observe(
        &mut agent.spans,
        vec![descendant(
            300,
            1100,
            "cargo test",
            ProcessOrigin::Runner,
            false,
        )],
        1200,
    );
    let text = explain::report_tasks(&agent, &Classifier::default(), 4000);
    assert!(
        text.contains("  pid 300 in turn Runner  \"cargo test\"\n"),
        "{text}"
    );
}

#[test]
fn should_strip_control_characters_when_a_task_command_is_hostile() {
    let mut agent = agent(Harness::Claude);
    between_turns_with(&mut agent.spans, "echo \u{1b}[31m\nred");
    let text = explain::report_tasks(&agent, &Classifier::default(), 4000);
    assert!(!text.contains('\u{1b}'), "{text}");
    assert!(text.contains("\"echo  [31m red\""), "{text}");
}

#[test]
fn should_list_a_previous_session_when_it_has_tasks() {
    let mut agent = agent(Harness::Claude);
    let mut old = Spans::default();
    between_turns_with(&mut old, "cargo build");
    old.tasks.close(3000);
    agent.previous.push(("old".into(), old));
    agent.previous.push(("empty".into(), Spans::default()));
    let text = explain::report_tasks(&agent, &Classifier::default(), 5000);
    assert!(text.contains("previous session: old\ncandidate: Idle decided by no open task\n  b1 Process Declared ended OwnerGone 2s ago"), "{text}");
    assert!(!text.contains("previous session: empty"), "{text}");
}

async fn store(agents: Vec<Agent>) -> tokio::sync::mpsc::Sender<Query> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Query>(2);
    tokio::spawn(async move {
        while let Some(query) = rx.recv().await {
            let _ = query.reply.send(History {
                version: 1,
                generated_at: 0,
                agents: agents.clone(),
                usage: Vec::new(),
                activity: Vec::new(),
                focus: Vec::new(),
            });
        }
    });
    tx
}

#[tokio::test]
async fn should_use_the_classifier_it_is_given_when_explaining_tasks() {
    common::default_config();
    let mut agent = agent(Harness::Claude);
    between_turns_with(&mut agent.spans, "npm run dev");
    let tx = store(vec![agent]).await;
    let work = Classifier {
        server: Vec::new(),
        work: vec!["npm run dev".into()],
    };
    let text = explain::run(&tx, "--tasks 42", &work).await;
    assert!(text.contains("role Work by Override"), "{text}");
}

#[tokio::test]
async fn should_keep_explain_pid_output_unchanged_when_tasks_is_absent() {
    common::default_config();
    let tx = store(vec![agent(Harness::Claude)]).await;
    let plain = explain::run(&tx, "42", &Classifier::default()).await;
    assert_eq!(plain, explain::report(&agent(Harness::Claude), 0));
    assert!(!plain.contains("candidate:"), "{plain}");
    let tasks = explain::run(&tx, "--tasks 42", &Classifier::default()).await;
    assert!(tasks.starts_with("pid 42 claude demo "), "{tasks}");
    assert!(
        tasks.contains("candidate: Idle decided by no open task\n"),
        "{tasks}"
    );
    assert_eq!(
        explain::run(&tx, " --tasks  42 ", &Classifier::default()).await,
        tasks
    );
    assert_eq!(
        explain::run(&tx, "--tasks 7", &Classifier::default()).await,
        "error: no session with pid 7\n"
    );
}

#[tokio::test]
async fn should_print_the_usage_error_when_the_argument_is_not_a_pid() {
    let tx = store(Vec::new()).await;
    for bad in [
        "",
        "abc",
        "--tasks",
        "--tasks abc",
        "--task 42",
        "42 --tasks",
        "--tasks 1 2",
        "--tasks --tasks 1",
    ] {
        assert_eq!(
            explain::run(&tx, bad, &Classifier::default()).await,
            "error: usage: explain [--tasks] PID\n",
            "{bad:?}"
        );
    }
}
