mod common;

use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use switchboard::{
    Harness, adapter, model::events::EventKind, model::spans::Spans, process::ProcessKey,
};

// What the previous release's installers passed, keyed by native hook.
const OLD_CLAUDE: [(&str, &str); 11] = [
    ("SessionStart", "SessionStart"),
    ("UserPromptSubmit", "RunStart"),
    ("PreToolUse", "PreToolUse"),
    ("PermissionRequest", "AttentionRaise"),
    ("PostToolUse", "AttentionClear"),
    ("PostToolUseFailure", "PostToolUseFailure"),
    ("PermissionDenied", "PermissionDenied"),
    ("Stop", "RunEnd"),
    ("StopFailure", "RunFailed"),
    ("SubagentStart", "ChildSpawn"),
    ("SubagentStop", "ChildStop"),
];

const OLD_CODEX: [(&str, &str); 8] = [
    ("SessionStart", "SessionStart"),
    ("SessionEnd", "SessionEnd"),
    ("UserPromptSubmit", "RunStart"),
    ("PreToolUse", "PreToolUse"),
    ("PermissionRequest", "AttentionRaise"),
    ("PostToolUse", "AttentionClear"),
    ("Stop", "RunEnd"),
    ("Interrupt", "Interrupt"),
];

const KEY: ProcessKey = ProcessKey {
    pid: 7,
    starttime: 1,
    boot: 1,
};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn installed(file: &str) -> Vec<(String, String)> {
    let text = fs::read_to_string(root().join("examples").join(file)).unwrap();
    let config: Value = serde_json::from_str(&text).unwrap();
    config["hooks"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(native, entries)| {
            let command = entries[0]["hooks"][0]["command"].as_str().unwrap();
            let event = command.split_whitespace().nth(2).unwrap();
            (native.clone(), event.to_owned())
        })
        .collect()
}

fn payloads() -> Vec<Value> {
    vec![
        json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1"}),
        json!({"session_id":"s", "agent_id":"a1", "tool_name":"Bash", "tool_use_id":"c2", "is_interrupt":true}),
        json!({"session_id":"s", "tool_name":"AskUserQuestion", "tool_use_id":"c3"}),
        json!({"session_id":"s", "tool_name":"request_user_input", "tool_use_id":"c4"}),
        json!({"session_id":"s", "error":"rate_limit", "last_assistant_message":"You've hit your session limit"}),
        json!({"session_id":"s", "error_message":"You have hit your usage limit"}),
        json!({"session_id":"s", "session_name":"title", "model":"m"}),
    ]
}

fn events(harness: Harness, payload: &Value, event: &str) -> String {
    format!(
        "{:?}",
        adapter::hook_events(harness, payload, event, Some(KEY), 10)
    )
}

fn statuses(harness: Harness, names: &[&str]) -> Vec<String> {
    let mut spans = Spans::default();
    let payload = json!({"session_id":"s", "tool_name":"Bash", "tool_use_id":"c1"});
    names
        .iter()
        .map(|name| {
            for event in adapter::hook_events(harness, &payload, name, Some(KEY), 10) {
                if let EventKind::Hook(hook) = event.kind {
                    spans.apply(&hook, 10);
                }
            }
            format!("{:?}", spans.status())
        })
        .collect()
}

fn same_as_old(harness: Harness, old: &[(&str, &str)], file: &str) {
    common::default_config();
    let new = installed(file);
    assert_eq!(new.len(), old.len(), "{file}");
    for (native, old_event) in old {
        let (_, new_event) = new.iter().find(|(n, _)| n == native).unwrap();
        for payload in payloads() {
            assert_eq!(
                events(harness, &payload, old_event),
                events(harness, &payload, new_event),
                "{native}: {old_event} vs {new_event} on {payload}"
            );
        }
    }
    let run = [
        "UserPromptSubmit",
        "PreToolUse",
        "PermissionRequest",
        "PostToolUse",
        "Stop",
    ];
    let old_run: Vec<&str> = run
        .iter()
        .map(|native| old.iter().find(|(n, _)| n == native).unwrap().1)
        .collect();
    let new_run: Vec<&str> = run
        .iter()
        .map(|native| new.iter().find(|(n, _)| n == native).unwrap().1.as_str())
        .collect();
    assert_eq!(statuses(harness, &old_run), statuses(harness, &new_run));
}

#[test]
fn should_produce_the_same_events_when_a_claude_hook_from_the_previous_release_fires() {
    same_as_old(Harness::Claude, &OLD_CLAUDE, "claude-hooks.json");
}

#[test]
fn should_produce_the_same_events_when_a_codex_hook_from_the_previous_release_fires() {
    same_as_old(Harness::Codex, &OLD_CODEX, "codex-hooks.json");
}

#[test]
fn should_produce_the_same_events_when_an_older_pi_or_opencode_plugin_resolves_a_dialog() {
    common::default_config();
    let payload = json!({"session_id":"s", "tool_use_id":"pi-dialog"});
    for harness in [Harness::Pi, Harness::Opencode] {
        assert_eq!(
            events(harness, &payload, "PermissionResolved"),
            events(harness, &payload, "AttentionClear")
        );
    }
    assert_eq!(
        events(Harness::Opencode, &payload, "RunEnd"),
        events(Harness::Opencode, &payload, "RunInterrupted")
    );
}

#[test]
fn should_install_only_neutral_names_when_writing_hook_configs() {
    common::default_config();
    let harnesses = [
        Harness::Claude,
        Harness::Codex,
        Harness::Pi,
        Harness::Opencode,
    ];
    for (file, harness) in [
        ("claude-hooks.json", Harness::Claude),
        ("codex-hooks.json", Harness::Codex),
    ] {
        for (native, event) in installed(file) {
            for other in harnesses {
                assert_eq!(
                    adapter::neutral_event(other, &event),
                    event,
                    "{file} {native}"
                );
            }
            let parsed = adapter::hook_events(harness, &rich(), &event, Some(KEY), 10);
            assert!(!parsed.is_empty(), "{file} {event}");
        }
    }
}

#[test]
fn should_drop_a_native_name_when_the_harness_has_no_alias_for_it() {
    common::default_config();
    let payload = rich();
    assert_eq!(events(Harness::Pi, &payload, "PreToolUse"), "[]");
    assert_eq!(events(Harness::Codex, &payload, "PermissionDenied"), "[]");
    assert_eq!(
        events(Harness::Claude, &payload, "PermissionResolved"),
        "[]"
    );
    assert_eq!(events(Harness::Claude, &payload, "Interrupt"), "[]");
}

fn rich() -> Value {
    json!({"session_id":"s", "tool_use_id":"c", "agent_id":"a", "message_id":"m", "start":1})
}

struct Row {
    neutral: String,
    cells: Vec<String>,
}

fn table() -> Vec<Row> {
    let text = fs::read_to_string(root().join("docs/hooks.md")).unwrap();
    let rows: Vec<Row> = text
        .lines()
        .filter(|line| line.starts_with("| `"))
        .map(|line| {
            let cells: Vec<String> = line
                .trim_matches('|')
                .split(" | ")
                .map(|cell| cell.trim().to_owned())
                .collect();
            assert_eq!(cells.len(), 6, "{line}");
            Row {
                neutral: cells[0].trim_matches('`').to_owned(),
                cells,
            }
        })
        .collect();
    assert!(rows.len() > 10);
    rows
}

fn present(cell: &str) -> bool {
    cell != "—"
}

fn quoted(cell: &str) -> Vec<String> {
    cell.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

#[test]
fn should_accept_every_documented_name_when_the_hook_parses_it() {
    common::default_config();
    for row in table() {
        let parsed = switchboard::hook::parse(&rich(), &row.neutral, Some(KEY), 10);
        assert_eq!(
            parsed.is_some(),
            row.neutral != "Heartbeat",
            "{}",
            row.neutral
        );
    }
}

#[test]
fn should_match_the_report_column_when_report_parses_each_name() {
    for row in table() {
        let datagram = json!({"v":1, "source":"aider", "session_id":"a", "event":row.neutral});
        let accepted = switchboard::report::parse(datagram.to_string().as_bytes(), 0).is_ok();
        assert_eq!(accepted, present(&row.cells[5]), "{}", row.neutral);
        if accepted {
            assert_eq!(quoted(&row.cells[5]), std::slice::from_ref(&row.neutral));
        }
    }
}

#[test]
fn should_match_the_installers_and_alias_tables_when_reading_the_claude_and_codex_columns() {
    let rows = table();
    for (column, file, harness) in [
        (1, "claude-hooks.json", Harness::Claude),
        (2, "codex-hooks.json", Harness::Codex),
    ] {
        let config = installed(file);
        for row in &rows {
            let mut documented = quoted(&row.cells[column]);
            let mut wired: Vec<String> = config
                .iter()
                .filter(|(_, event)| *event == row.neutral)
                .map(|(native, _)| native.clone())
                .collect();
            documented.sort();
            wired.sort();
            assert_eq!(documented, wired, "{file} {}", row.neutral);
        }
        for (native, neutral) in adapter::hook_aliases(harness) {
            let row = rows.iter().find(|row| row.neutral == *neutral).unwrap();
            assert!(
                quoted(&row.cells[column]).contains(&native.to_string()),
                "{native}"
            );
        }
    }
}

#[test]
fn should_match_the_plugin_sources_when_reading_the_pi_and_opencode_columns() {
    let rows = table();
    for (column, file, harness) in [
        (3, "integrations/pi/switchboard.ts", Harness::Pi),
        (4, "integrations/opencode/tui.js", Harness::Opencode),
    ] {
        let source = fs::read_to_string(root().join(file)).unwrap();
        for row in &rows {
            let sent = source.contains(&format!("\"{}\"", row.neutral));
            assert_eq!(sent, present(&row.cells[column]), "{file} {}", row.neutral);
        }
        for (_, neutral) in adapter::hook_aliases(harness) {
            assert!(rows.iter().any(|row| row.neutral == *neutral), "{neutral}");
        }
    }
}

#[test]
fn should_parse_the_table_when_a_row_has_dashes_and_lists() {
    assert!(!present("—"));
    assert!(present("session selected or renamed"));
    assert_eq!(
        quoted("`permission.asked`, `form.created`"),
        ["permission.asked", "form.created"]
    );
    assert!(quoted("—").is_empty());
}
