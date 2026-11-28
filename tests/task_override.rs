mod common;

use std::sync::Once;
use switchboard::{
    Harness, Process, config, explain,
    model::agents::Agent,
    model::commands,
    model::events::{Action, Hook, TaskDeclared},
    model::ingest::Query,
    model::tasks::{TaskId, TaskKind},
    view::History,
};

static CONFIG: Once = Once::new();
static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn configure() -> std::path::PathBuf {
    let path = common::scratch(format!(
        "switchboard-task-override-{}.config",
        std::process::id()
    ));
    CONFIG.call_once(|| {
        std::fs::write(&path, "# mine\nrecord history\nwork cargo test\n").unwrap();
        // SAFETY: every test calls configure first, and Once holds the others until this returns.
        unsafe { std::env::set_var("SWITCHBOARD_CONFIG", &path) };
    });
    path
}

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

fn agent_with(command: &str) -> Agent {
    let mut agent = Agent::new(
        Process {
            pid: 42,
            ppid: 1,
            tty: 1,
            harness: Harness::Claude,
            cwd: None,
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 1,
            boot: 1,
            parent: None,
        },
        0,
    );
    agent.session = Some("s".into());
    agent.spans.apply(&hook(Action::RunStart), 1000);
    agent.spans.tasks.declared(&TaskDeclared {
        key: None,
        session: "s".into(),
        id: TaskId::Harness("b1".into()),
        kind: TaskKind::Process,
        command: Some(command.into()),
        role: None,
        start: 1500,
    });
    agent.spans.apply(&hook(Action::RunEnd), 2000);
    agent
}

async fn store(agent: Agent) -> tokio::sync::mpsc::Sender<Query> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Query>(2);
    tokio::spawn(async move {
        while let Some(query) = rx.recv().await {
            let _ = query.reply.send(History {
                version: 1,
                generated_at: 0,
                agents: vec![agent.clone()],
                usage: Vec::new(),
                activity: Vec::new(),
                focus: Vec::new(),
            });
        }
    });
    tx
}

fn read(path: &std::path::Path) -> String {
    std::fs::read_to_string(path).unwrap()
}

#[test]
fn should_derive_a_three_word_prefix_when_a_command_has_wrappers_and_arguments() {
    assert_eq!(
        commands::pattern("cargo test --no-fail-fast").as_deref(),
        Some("cargo test --no-fail-fast")
    );
    assert_eq!(
        commands::pattern("cd app && nohup npm run dev --port 1").as_deref(),
        Some("npm run dev")
    );
    assert_eq!(
        commands::pattern("npx vite --host").as_deref(),
        Some("vite --host")
    );
    assert_eq!(commands::pattern("echo hi"), None);
    assert_eq!(commands::pattern(""), None);
}

#[test]
fn should_append_one_line_and_drop_the_opposite_line_when_rewriting_a_pattern() {
    let text = "record history\nwork make watch # keep\nserver make watch\n";
    assert_eq!(
        config::rewrite_pattern(text, "server", "make watch"),
        "record history\nserver make watch\n"
    );
    assert_eq!(
        config::rewrite_pattern(text, "work", "make watch"),
        "record history\nwork make watch # keep\n"
    );
    assert_eq!(
        config::rewrite_pattern("", "work", "make test"),
        "work make test\n"
    );
    assert_eq!(
        config::rewrite_pattern("work make test\n", "work", "make test"),
        "work make test\n"
    );
}

#[tokio::test]
async fn should_write_a_server_line_and_replace_the_work_line_when_a_task_is_set_to_service() {
    let _guard = LOCK.lock().await;
    let path = configure();
    std::fs::write(&path, "# mine\nrecord history\nwork cargo test\n").unwrap();
    let tx = store(agent_with("cargo test --no-fail-fast")).await;
    let reply = explain::set_role(&tx, "b1 service").await;
    assert!(
        reply.starts_with("server cargo test --no-fail-fast written to "),
        "{reply}"
    );
    assert!(
        reply.ends_with("restart the daemon to apply it\n"),
        "{reply}"
    );
    assert_eq!(
        read(&path),
        "# mine\nrecord history\nwork cargo test\nserver cargo test --no-fail-fast\n"
    );
    let patterns = config::server_patterns().unwrap();
    assert_eq!(
        patterns.server,
        vec!["cargo test --no-fail-fast".to_owned()]
    );
}

#[tokio::test]
async fn should_write_a_work_line_when_a_task_is_set_to_work_and_leave_the_file_valid() {
    let _guard = LOCK.lock().await;
    let path = configure();
    std::fs::write(&path, "record history\n").unwrap();
    let tx = store(agent_with("npm run dev --port 4000")).await;
    let reply = explain::set_role(&tx, "b1 work").await;
    assert!(reply.starts_with("work npm run dev written to "), "{reply}");
    assert_eq!(read(&path), "record history\nwork npm run dev\n");
    assert!(config::server_patterns().is_ok());
    let again = explain::set_role(&tx, "b1 work").await;
    assert!(again.starts_with("work npm run dev written to "), "{again}");
    assert_eq!(read(&path), "record history\nwork npm run dev\n");
}

#[tokio::test]
async fn should_print_an_error_and_leave_the_file_when_the_argument_or_task_is_wrong() {
    let _guard = LOCK.lock().await;
    let path = configure();
    std::fs::write(&path, "record history\n").unwrap();
    let tx = store(agent_with("cargo test")).await;
    for bad in ["", "b1", "b1 server", "b1 service now", "service b1"] {
        assert_eq!(
            explain::set_role(&tx, bad).await,
            "error: usage: task ID service|work\n",
            "{bad:?}"
        );
    }
    assert_eq!(
        explain::set_role(&tx, "nope work").await,
        "error: no task nope with a command\n"
    );
    let tx = store(agent_with("echo hi")).await;
    assert_eq!(
        explain::set_role(&tx, "b1 work").await,
        "error: no command prefix to match in task b1\n"
    );
    assert_eq!(read(&path), "record history\n");
}
