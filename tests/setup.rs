mod common;
use std::fs;
use std::path::{Path, PathBuf};
use switchboard::setup::{
    Agent, Facts, Harness, Health, Level, daemon_pids, evaluate, failed, harnesses, parse_health,
    plist_agent, release_of, report,
};

const VERSION: &str = "0.1.0+abc1234";

fn health(accessibility: Option<bool>) -> Health {
    Health {
        version: VERSION.into(),
        pid: 42,
        accessibility,
    }
}

fn healthy() -> Facts {
    Facts {
        installed: Some(VERSION.into()),
        health: Some(health(Some(true))),
        daemon_pids: vec![42],
        agents: vec![
            Agent {
                label: "com.switchboard.daemon".into(),
                program: "/Users/user/Library/Application Support/switchboard/switchboard-launch"
                    .into(),
            },
            Agent {
                label: "com.switchboard.ui".into(),
                program: "/Users/user/Library/Application Support/switchboard/switchboard-launch"
                    .into(),
            },
        ],
        shadows: vec![],
        harnesses: vec![Harness {
            name: "Claude Code",
            hooked: true,
        }],
        dashboard: Some(("127.0.0.1:8788".parse().unwrap(), true)),
        unsupported_desktop: None,
        desktop_missing: None,
    }
}

fn level_of(facts: &Facts, check: &str) -> Vec<Level> {
    evaluate(facts)
        .into_iter()
        .filter(|f| f.check == check)
        .map(|f| f.level)
        .collect()
}

#[test]
fn should_pass_every_check_when_one_current_daemon_runs_with_hooks_and_access() {
    let findings = evaluate(&healthy());
    assert!(
        findings.iter().all(|f| f.level == Level::Ok),
        "{findings:?}"
    );
    assert!(!failed(&findings));
}

#[test]
fn should_fail_when_no_daemon_is_running() {
    let facts = Facts {
        health: None,
        daemon_pids: vec![],
        ..healthy()
    };
    assert_eq!(level_of(&facts, "daemon"), [Level::Fail]);
    assert!(failed(&evaluate(&facts)));
}

#[test]
fn should_fail_when_two_daemons_are_running() {
    let facts = Facts {
        daemon_pids: vec![42, 1060],
        ..healthy()
    };
    let findings = evaluate(&facts);
    let daemon = findings.iter().find(|f| f.check == "daemon").unwrap();
    assert_eq!(daemon.level, Level::Fail);
    assert!(daemon.detail.contains("1060"), "{}", daemon.detail);
}

#[test]
fn should_fail_when_a_daemon_runs_but_does_not_answer_health() {
    let facts = Facts {
        health: None,
        daemon_pids: vec![1060],
        ..healthy()
    };
    assert_eq!(level_of(&facts, "daemon"), [Level::Fail]);
}

#[test]
fn should_fail_when_the_running_version_differs_from_the_installed_one() {
    let facts = Facts {
        installed: Some("0.1.0+def5678".into()),
        ..healthy()
    };
    assert_eq!(level_of(&facts, "version"), [Level::Fail]);
}

#[test]
fn should_warn_and_not_compare_versions_when_run_from_a_build_tree() {
    let facts = Facts {
        installed: None,
        ..healthy()
    };
    assert_eq!(level_of(&facts, "version"), [Level::Warn]);
    assert!(!failed(&evaluate(&facts)));
}

#[test]
fn should_fail_when_another_launchd_agent_starts_switchboard() {
    let mut facts = healthy();
    facts.agents.push(Agent {
        label: "org.example.switchboard".into(),
        program: "/Users/user/.local/share/switchboard/current/switchboard".into(),
    });
    let findings = evaluate(&facts);
    let stray: Vec<_> = findings.iter().filter(|f| f.check == "launchd").collect();
    assert_eq!(stray.len(), 1);
    assert_eq!(stray[0].level, Level::Fail);
    assert!(stray[0].detail.contains("org.example.switchboard"));
}

#[test]
fn should_warn_when_another_switchboard_is_on_path() {
    let facts = Facts {
        shadows: vec![PathBuf::from("/opt/homebrew/bin/switchboard")],
        ..healthy()
    };
    assert_eq!(level_of(&facts, "path"), [Level::Warn]);
    assert!(!failed(&evaluate(&facts)));
}

#[test]
fn should_warn_only_for_the_harness_that_has_no_hooks() {
    let facts = Facts {
        harnesses: vec![
            Harness {
                name: "Claude Code",
                hooked: true,
            },
            Harness {
                name: "Codex",
                hooked: false,
            },
        ],
        ..healthy()
    };
    let findings = evaluate(&facts);
    let hooks: Vec<_> = findings.iter().filter(|f| f.check == "hooks").collect();
    assert_eq!(
        hooks.iter().map(|f| f.level).collect::<Vec<_>>(),
        [Level::Ok, Level::Warn]
    );
    assert!(hooks[1].detail.contains("Codex"));
    assert!(!failed(&findings));
}

#[test]
fn should_report_no_hooks_when_no_harness_is_installed() {
    let facts = Facts {
        harnesses: vec![],
        ..healthy()
    };
    assert!(level_of(&facts, "hooks").is_empty());
}

fn home(name: &str) -> PathBuf {
    common::scratch_dir(format!("switchboard-setup-{name}-{}", std::process::id()))
}

fn write(home: &Path, path: &str, text: &str) {
    let path = home.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn hook_report(home: &Path) -> String {
    let facts = Facts {
        harnesses: harnesses(home),
        ..healthy()
    };
    report(&evaluate(&facts))
        .lines()
        .filter(|line| line[5..].starts_with("hooks "))
        .map(|line| format!("{line}\n"))
        .collect()
}

#[test]
fn should_report_no_harness_when_the_home_has_no_config_dirs() {
    let home = home("empty");
    fs::create_dir_all(home.join(".config/opencode")).unwrap();
    assert_eq!(harnesses(&home), []);
    assert_eq!(hook_report(&home), "");
}

#[test]
fn should_warn_for_each_harness_when_its_config_dir_has_no_hooks() {
    let home = home("unhooked");
    for dir in [".claude", ".codex", ".pi", ".config/opencode"] {
        fs::create_dir_all(home.join(dir)).unwrap();
    }
    assert_eq!(
        hook_report(&home),
        "warn hooks     Claude Code has no Switchboard hooks\n\
         warn hooks     Codex has no Switchboard hooks\n\
         warn hooks     Pi has no Switchboard hooks\n"
    );
}

#[test]
fn should_report_hooks_installed_when_each_harness_has_its_marker() {
    let home = home("hooked");
    write(
        &home,
        ".claude/settings.json",
        r#"{"hooks":{"Stop":[{"hooks":[{"command":"switchboard-hook"}]}]}}"#,
    );
    write(
        &home,
        ".codex/hooks.json",
        r#"{"command":"switchboard-hook"}"#,
    );
    write(&home, ".pi/agent/extensions/switchboard.ts", "");
    assert_eq!(
        hook_report(&home),
        "ok   hooks     Claude Code hooks installed\n\
         ok   hooks     Codex hooks installed\n\
         ok   hooks     Pi hooks installed\n"
    );
}

#[test]
fn should_warn_when_the_hook_file_exists_but_lacks_the_marker() {
    let home = home("unmarked");
    write(&home, ".claude/settings.json", r#"{"hooks":{}}"#);
    fs::create_dir_all(home.join(".codex/hooks.json")).unwrap();
    write(&home, ".pi/agent/extensions/other.ts", "switchboard-hook");
    write(&home, ".pi/settings.json", "switchboard-hook");
    assert_eq!(
        harnesses(&home),
        [
            Harness {
                name: "Claude Code",
                hooked: false,
            },
            Harness {
                name: "Codex",
                hooked: false,
            },
            Harness {
                name: "Pi",
                hooked: false,
            },
        ]
    );
}

#[test]
fn should_report_only_the_harnesses_whose_config_dir_exists() {
    let home = home("partial");
    write(&home, ".codex/hooks.json", "switchboard-hook");
    fs::create_dir_all(home.join(".pi")).unwrap();
    write(&home, ".claude", "not a directory");
    assert_eq!(
        hook_report(&home),
        "ok   hooks     Codex hooks installed\n\
         warn hooks     Pi has no Switchboard hooks\n"
    );
}

#[test]
fn should_warn_when_accessibility_is_not_granted() {
    let facts = Facts {
        health: Some(health(Some(false))),
        ..healthy()
    };
    assert_eq!(level_of(&facts, "access"), [Level::Warn]);
    assert!(!failed(&evaluate(&facts)));
}

#[test]
fn should_skip_accessibility_when_the_platform_has_no_grant() {
    let facts = Facts {
        health: Some(health(None)),
        ..healthy()
    };
    assert!(level_of(&facts, "access").is_empty());
}

#[test]
fn should_fail_when_the_dashboard_does_not_answer() {
    let facts = Facts {
        dashboard: Some(("127.0.0.1:8788".parse().unwrap(), false)),
        ..healthy()
    };
    assert_eq!(level_of(&facts, "dashboard"), [Level::Fail]);
}

#[test]
fn should_skip_the_dashboard_when_none_is_configured() {
    let facts = Facts {
        dashboard: None,
        ..healthy()
    };
    assert!(level_of(&facts, "dashboard").is_empty());
}

#[test]
fn should_name_the_desktop_and_warn_when_focus_is_not_supported_there() {
    let facts = Facts {
        unsupported_desktop: Some("GNOME on Wayland".into()),
        ..healthy()
    };
    let findings = evaluate(&facts);
    assert_eq!(level_of(&facts, "desktop"), [Level::Warn]);
    assert!(!failed(&findings));
    assert!(
        switchboard::setup::report(&findings)
            .contains("warn desktop   GNOME on Wayland: focus is not supported there yet\n")
    );
    assert!(level_of(&healthy(), "desktop").is_empty());
}

#[test]
fn should_name_the_missing_desktop_extension_and_warn_when_focus_needs_it() {
    let facts = Facts {
        desktop_missing: Some("gdbus, from GLib".into()),
        ..healthy()
    };
    let findings = evaluate(&facts);
    assert_eq!(level_of(&facts, "desktop"), [Level::Warn]);
    assert!(!failed(&findings));
    assert!(
        switchboard::setup::report(&findings)
            .contains("warn desktop   focus needs gdbus, from GLib\n")
    );
}

#[test]
fn should_count_only_daemons_when_reading_ps() {
    let ps = "\
  1060 /Users/user/.local/share/switchboard/current/switchboard
 97849 /Users/user/Library/Application Support/switchboard/switchboard-launch /Users/user/.local/bin/switchboard
 97872 /Users/user/.local/bin/switchboard
 98039 /Users/user/.local/bin/switchboard ui
 93957 /Users/user/.local/bin/switchboard stream
   501 switchboard
   777 /usr/bin/vim /tmp/switchboard
   778 /usr/bin/switchboard-hook
";
    assert_eq!(daemon_pids(ps), [1060, 97872, 501]);
}

#[test]
fn should_read_the_label_and_program_of_a_plist_that_starts_switchboard() {
    let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>org.example.switchboard</string>
	<key>ProgramArguments</key>
	<array>
		<string>/Users/user/.local/share/switchboard/current/switchboard</string>
	</array>
</dict>
</plist>"#;
    let agent = plist_agent(text).unwrap();
    assert_eq!(agent.label, "org.example.switchboard");
    assert_eq!(
        agent.program,
        "/Users/user/.local/share/switchboard/current/switchboard"
    );
}

#[test]
fn should_read_the_installers_own_plist_as_starting_switchboard() {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/switchboard.plist"),
    )
    .unwrap();
    let agent = plist_agent(&text).expect("examples/switchboard.plist starts switchboard");
    assert_eq!(agent.label, "com.switchboard.daemon");
}

#[test]
fn should_ignore_a_plist_that_starts_something_else() {
    let text = "<key>Label</key><string>com.example.other</string><key>ProgramArguments</key><array><string>/usr/bin/other</string></array>";
    assert_eq!(plist_agent(text), None);
}

#[test]
fn should_ignore_a_plist_without_program_arguments() {
    let text = "<key>Label</key><string>com.example.other</string><key>Program</key><string>/x/switchboard</string>";
    assert_eq!(plist_agent(text), None);
}

#[test]
fn should_parse_the_daemons_health_reply() {
    let reply = "{\"version\":\"0.1.0+abc1234\",\"pid\":42,\"accessibility\":false}\n";
    assert_eq!(parse_health(reply), Some(health(Some(false))));
    let linux = "{\"version\":\"0.1.0+abc1234\",\"pid\":42,\"accessibility\":null}\n";
    assert_eq!(parse_health(linux), Some(health(None)));
}

#[test]
fn should_reject_a_reply_that_is_not_health_when_an_older_daemon_answers() {
    assert_eq!(
        parse_health("error: target unavailable or unknown command\n"),
        None
    );
    assert_eq!(parse_health("{\"pid\":42}"), None);
}

#[test]
fn should_name_the_release_when_the_binary_runs_from_a_release_directory() {
    let exe = Path::new("/home/user/.local/share/switchboard/releases/0.1.0+abc1234/switchboard");
    let (root, version) = release_of(exe).unwrap();
    assert_eq!(root, Path::new("/home/user/.local/share/switchboard"));
    assert_eq!(version, VERSION);
}

#[test]
fn should_name_no_release_when_the_binary_runs_from_a_build_tree() {
    assert_eq!(
        release_of(Path::new(
            "/home/user/switchboard/target/release/switchboard"
        )),
        None
    );
}
