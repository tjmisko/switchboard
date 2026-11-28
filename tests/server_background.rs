mod common;

use serde_json::{Value, json};
use std::sync::Once;
use switchboard::hook;
use switchboard::model::events::{Background, EventKind, Hook};
use switchboard::model::spans::Spans;
use switchboard::model::status::Status;

static CONFIG: Once = Once::new();

fn configure() {
    CONFIG.call_once(|| {
        let path = common::scratch(format!("switchboard-server-background-{}.config", std::process::id()));
        std::fs::write(&path, "server zola serve\nwork tail -f\n").unwrap();
        // SAFETY: every test calls configure first, and Once holds the others until this returns.
        unsafe { std::env::set_var("SWITCHBOARD_CONFIG", &path) };
    });
}

fn parsed(payload: Value, event: &str) -> Hook {
    configure();
    let record = hook::parse(&payload, event, None, 10).unwrap();
    let decoded = switchboard::wire::decode(&switchboard::wire::encode(&record).unwrap()).unwrap();
    match decoded.kind {
        EventKind::Hook(h) => h,
        _ => panic!("not a hook"),
    }
}

fn shell(command: &str) -> Value {
    json!({"id":"b", "type":"shell", "status":"running", "command":command})
}

fn stop(tasks: Value) -> Hook {
    parsed(json!({"session_id":"s", "background_tasks": tasks}), "Stop")
}

fn status_after_stop(tasks: Value) -> Status {
    let mut spans = Spans::default();
    spans.apply(&parsed(json!({"session_id":"s"}), "UserPromptSubmit"), 1000);
    spans.apply(&stop(tasks), 2000);
    spans.status()
}

#[test]
fn should_show_idle_after_stop_when_the_only_background_task_is_a_server() {
    for command in ["npx astro dev --port 4391", "npm run dev", "vite", "nohup npm run dev > log 2>&1 &", "zola serve"] {
        assert_eq!(stop(json!([shell(command)])).background, Background::None, "{command}");
        assert_eq!(status_after_stop(json!([shell(command)])), Status::Idle, "{command}");
    }
}

#[test]
fn should_show_delegating_after_stop_when_a_background_task_is_not_a_server() {
    for command in ["cargo test --no-fail-fast", "npm run build", "zola build"] {
        assert_eq!(stop(json!([shell(command)])).background, Background::Shell, "{command}");
        assert_eq!(status_after_stop(json!([shell(command)])), Status::Delegating, "{command}");
    }
}

#[test]
fn should_show_delegating_after_stop_when_a_server_runs_beside_real_work() {
    let tasks = json!([shell("npx astro dev"), shell("cargo test")]);
    assert_eq!(stop(tasks.clone()).background, Background::Shell);
    assert_eq!(status_after_stop(tasks), Status::Delegating);
}

#[test]
fn should_count_a_default_server_as_background_when_a_work_prefix_matches() {
    let tasks = json!([shell("tail -f build.log")]);
    assert_eq!(stop(tasks.clone()).background, Background::Shell);
    assert_eq!(status_after_stop(tasks), Status::Delegating);
}

#[test]
fn should_show_idle_after_stop_when_a_compound_command_starts_a_server() {
    for command in ["cd ~/Projects/app && npx astro dev --port 4391", "npm run build && npm run dev", "(cd site && npm start)"] {
        assert_eq!(status_after_stop(json!([shell(command)])), Status::Idle, "{command}");
    }
}

#[test]
fn should_keep_firm_background_when_a_server_shell_runs_beside_a_subagent() {
    let tasks = json!([shell("npm run dev"), {"id":"a", "type":"subagent", "status":"running"}]);
    assert_eq!(stop(tasks).background, Background::Firm);
}

fn claude_shell(command: &str) -> Vec<String> {
    let script = format!(
        "source /x/snapshot.sh 2>/dev/null || true && \\builtin shopt -u extglob 2>/dev/null || true && {{ \\builtin unalias -- 'which'; \\builtin unset -f -- 'which'; }} >/dev/null 2>&1 || true && {{ \\builtin unalias -- 'unsetenv'; \\builtin unset -f -- 'unsetenv'; }} >/dev/null 2>&1 || true && eval '{}' < /dev/null && pwd -P >| /tmp/cwd",
        command.replace('\'', "'\\''")
    );
    vec!["/bin/bash".into(), "-c".into(), script]
}

#[test]
fn should_read_the_command_when_a_claude_shell_wraps_it_in_eval() {
    use switchboard::process::shell_command;
    for command in ["cd ~/Projects/app && npx astro dev --port 4391", "echo 'a b' && npm run dev", "grep -r \"x y\" .", ""] {
        assert_eq!(shell_command(&claude_shell(command)).as_deref(), Some(command), "{command}");
    }
    let plain: Vec<String> = ["sh", "-c", "npm run dev"].map(String::from).into();
    assert_eq!(shell_command(&plain).as_deref(), Some("npm run dev"));
    let quoted: Vec<String> = ["bash", "-c", "eval \"npm run \\\"dev\\\"\" && true"].map(String::from).into();
    assert_eq!(shell_command(&quoted).as_deref(), Some("npm run \"dev\""));
}

#[test]
fn should_read_no_command_when_the_shell_has_no_script() {
    use switchboard::process::shell_command;
    for args in [vec![], vec!["bash".to_owned()], vec!["bash".to_owned(), "-c".to_owned()], vec!["bash".to_owned(), "script.sh".to_owned()]] {
        assert_eq!(shell_command(&args), None, "{args:?}");
    }
}

#[cfg(target_os = "linux")]
mod liveness {
    use super::{common, configure};
    use common::Tool;
    use std::collections::HashMap;
    use std::process::{Child, Command, Stdio};
    use switchboard::model::events::{Action, Background, Event, EventKind, Hook};
    use switchboard::model::live::LiveView;
    use switchboard::model::status::Status;
    use switchboard::{
        Harness, Process, Switchboard,
        process::{self, ProcessKey},
        sys,
    };

    fn me() -> ProcessKey {
        process::key_for_pid(std::process::id() as i32).unwrap()
    }

    fn hook(action: Action, background: Background, at: i64) -> Event {
        Event {
            at,
            kind: EventKind::Hook(Hook {
                key: Some(me().into()),
                session: "s".into(),
                writer: String::new(),
                correlation: None,
                action,
                user_input: false,
                label: None,
                tool: None,
                hint: false,
                background,
                model: None,
                provider: None,
                agent_type: None,
            }),
        }
    }

    fn waiting() -> Switchboard {
        let key = me();
        let mut board = Switchboard::new();
        board.apply(Event {
            at: 1,
            kind: EventKind::ProcessDetect(Process {
                pid: key.pid,
                ppid: 1,
                tty: 1,
                harness: Harness::Claude,
                cwd: None,
                state: sys::ProcState::Sleeping,
                starttime: key.starttime,
                boot: key.boot,
                parent: None,
            }),
        });
        board.apply(hook(Action::RunStart, Background::None, 10));
        board.apply(hook(Action::RunEnd, Background::Firm, 20));
        assert_eq!(status(&board), Status::Delegating);
        board
    }

    fn status(board: &Switchboard) -> Status {
        board.agents().find(|a| a.key() == me().into()).unwrap().spans.status()
    }

    fn shell(tool: &Tool, command: &str) -> Child {
        let script = format!("read line; exit; eval '{command}' < /dev/null && pwd -P");
        let child = Command::new(&tool.bin)
            .args(["-c", &script])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        common::wait_for_comm(child.id() as i32, &tool.comm);
        child
    }

    fn poll(board: &mut Switchboard, tool: &Tool, at: i64) -> usize {
        let view = LiveView::new(board, 1, at);
        let parents = process::shell_parents(&sys::processes(), |s| s.comm == tool.comm && !process::serving(s.pid));
        let gone = process::shells_gone(&view.targets, &parents, &mut HashMap::new());
        for key in &gone {
            board.apply(Event { at, kind: EventKind::ShellsGone(*key) });
        }
        gone.len()
    }

    fn finish(mut child: Child) {
        drop(child.stdin.take());
        child.wait().unwrap();
    }

    #[test]
    fn should_show_idle_on_the_next_poll_when_the_only_live_shell_runs_a_server() {
        configure();
        let tool = Tool::sh();
        for command in ["cd ~/Projects/app && npx astro dev --port 4391", "npm run dev", "zola serve"] {
            let child = shell(&tool, command);
            let mut board = waiting();
            assert_eq!(poll(&mut board, &tool, 30), 1, "{command}");
            assert_eq!(status(&board), Status::Idle, "{command}");
            finish(child);
        }
    }

    #[test]
    fn should_stay_delegating_when_a_live_shell_runs_real_work() {
        configure();
        let tool = Tool::sh();
        let child = shell(&tool, "cargo test --no-fail-fast");
        let mut board = waiting();
        assert_eq!(poll(&mut board, &tool, 30), 0);
        assert_eq!(status(&board), Status::Delegating);
        finish(child);
    }

    #[test]
    fn should_stay_delegating_when_a_work_prefix_overrides_a_default_server_shell() {
        configure();
        let tool = Tool::sh();
        let child = shell(&tool, "tail -f build.log");
        let mut board = waiting();
        assert_eq!(poll(&mut board, &tool, 30), 0);
        assert_eq!(status(&board), Status::Delegating);
        finish(child);
    }

    #[test]
    fn should_stay_delegating_until_real_work_ends_when_a_server_shell_runs_beside_it() {
        configure();
        let tool = Tool::sh();
        let server = shell(&tool, "npx astro dev");
        let work = shell(&tool, "cargo test");
        let mut board = waiting();
        assert_eq!(poll(&mut board, &tool, 30), 0);
        assert_eq!(status(&board), Status::Delegating);
        finish(work);
        assert_eq!(poll(&mut board, &tool, 40), 1);
        assert_eq!(status(&board), Status::Idle);
        finish(server);
    }
}
