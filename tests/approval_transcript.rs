use serde_json::json;
use std::io::Write;
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, Event, EventKind, Hook},
    model::live::LiveView,
    scan::Scanner,
};

mod common;

#[test]
fn transcript_results_clear_success_and_denial_for_each_writer_location() {
    for location in ["root", "child", "workflow"] {
        for rejected in [false, true] {
            let dir = common::scratch_dir(format!(
                "switchboard-approval-{location}-{rejected}-{}",
                std::process::id()
            ));
            let project = dir.join("-tmp-project");
            let subagents = project.join("session/subagents");
            let run = subagents.join("workflows/wf_test");
            std::fs::create_dir_all(&run).unwrap();
            std::fs::write(project.join("session.jsonl"), "").unwrap();
            std::fs::write(run.join("journal.jsonl"), "{}\n").unwrap();
            let (writer, path) = match location {
                "root" => ("", project.join("session.jsonl")),
                "child" => ("child", subagents.join("agent-child.jsonl")),
                _ => ("worker", run.join("agent-worker.jsonl")),
            };
            std::fs::write(&path, "").unwrap();
            let process = Process {
                pid: 42,
                ppid: 1,
                tty: 1,
                harness: Harness::Claude,
                cwd: Some("/tmp/project".into()),
                state: switchboard::sys::ProcState::Sleeping,
                starttime: 1,
                boot: 1,
                parent: None,
            };
            let key = process.process_key();
            let mut board = Switchboard::new();
            board.apply(Event {
                at: 1,
                kind: EventKind::ProcessDetect(process),
            });
            let hook = |writer: &str, action, at| Event {
                at,
                kind: EventKind::Hook(Hook {
                    key: Some(key.into()),
                    session: "session".into(),
                    writer: writer.into(),
                    correlation: Some("call".into()),
                    action,
                    user_input: false,
                    label: None,
                    tool: None,
                    hint: false,
                    model: None,
                    provider: None,
                    agent_type: None,
                }),
            };
            board.apply(hook("", Action::RunStart, 2));
            let view = LiveView::new(&board, 1, 2);
            let mut scanner = Scanner::default();
            let at = chrono::Utc::now().timestamp_millis();
            scanner.workflows(&dir, &view.targets, at);
            scanner.scan(&dir, &view.targets, at);
            board.apply(hook(writer, Action::AttentionRaise, at + 1));
            board.apply(hook("sibling", Action::AttentionRaise, at + 1));
            let record = json!({"type":"user", "timestamp":at + 2, "message":{"content":[
                {"type":"tool_result", "tool_use_id":"call", "is_error":rejected,
                    "content":"PRIVATE RESPONSE", "tool_input":"PRIVATE INPUT"}
            ]}});
            writeln!(
                std::fs::OpenOptions::new()
                    .append(true)
                    .open(&path)
                    .unwrap(),
                "{record}"
            )
            .unwrap();
            let events = scanner.scan(&dir, &view.targets, at + 3);
            let clears: Vec<_> = events
                .iter()
                .filter(
                    |e| matches!(&e.kind, EventKind::Hook(h) if h.action == Action::AttentionClear),
                )
                .collect();
            assert_eq!(clears.len(), 1, "{location}, rejected={rejected}");
            assert_eq!(clears[0].at, at + 2);
            let encoded = switchboard::wire::encode(clears[0]).unwrap();
            assert!(!String::from_utf8_lossy(&encoded).contains("PRIVATE"));
            for event in events {
                board.apply(event);
            }
            let spans = &board.agents().next().unwrap().spans;
            assert_eq!(spans.status(), Status::Permission);
            assert!(
                spans
                    .attention
                    .iter()
                    .find(|s| s.writer == writer)
                    .unwrap()
                    .end
                    .is_some()
            );
            assert!(
                spans
                    .attention
                    .iter()
                    .find(|s| s.writer == "sibling")
                    .unwrap()
                    .end
                    .is_none()
            );
            board.apply(hook("sibling", Action::AttentionClear, at + 4));
            assert_eq!(
                board.agents().next().unwrap().spans.status(),
                Status::Working
            );
            assert!(
                !scanner
                    .scan(&dir, &view.targets, at + 5)
                    .iter()
                    .any(|e| matches!(e.kind, EventKind::Hook(_)))
            );
        }
    }
}

#[test]
fn transcript_keeps_only_result_ids_from_user_messages() {
    let dir = common::scratch_dir(format!("switchboard-approval-slim-{}", std::process::id()));
    let path = dir.join("transcript.jsonl");
    let mut file = std::fs::File::create(&path).unwrap();
    for kind in ["assistant", "user"] {
        writeln!(
            file,
            "{}",
            json!({"type":kind, "timestamp":10, "message":{"content":[
                {"type":"tool_result", "tool_use_id":"valid-call", "content":"PRIVATE RESPONSE"},
                {"type":"tool_use", "id":"another-call", "input":"PRIVATE INPUT"},
                {"type":"tool_result", "tool_use_id":"../invalid"}
            ]}})
        )
        .unwrap();
    }
    let mut records = Vec::new();
    switchboard::claude::transcript::lines(&path, 0, |value| records.push(value));
    assert_eq!(records[0]["tool_results"], json!([]));
    assert_eq!(records[1]["tool_results"], json!(["valid-call"]));
    assert!(!format!("{records:?}").contains("PRIVATE"));
}
