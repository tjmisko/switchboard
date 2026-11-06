use switchboard::{Harness, process::interactive};

fn argv(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

#[test]
fn should_skip_claude_print_mode() {
    assert!(!interactive(Harness::Claude, &argv(&["claude", "-p", "hi"])));
    assert!(!interactive(Harness::Claude, &argv(&["claude", "--print", "hi"])));
}

#[test]
fn should_skip_claude_subcommands_when_first_positional_is_listed() {
    assert!(!interactive(Harness::Claude, &argv(&["claude", "mcp", "list"])));
}

#[test]
fn should_skip_codex_exec() {
    assert!(!interactive(Harness::Codex, &argv(&["codex", "exec", "do it"])));
}

#[test]
fn should_skip_when_daemon_flag_is_present() {
    assert!(!interactive(Harness::Claude, &argv(&["claude", "--daemon"])));
    assert!(!interactive(Harness::Pi, &argv(&["pi", "--daemonize"])));
}

#[test]
fn should_keep_an_interactive_claude_with_a_resume_flag() {
    assert!(interactive(Harness::Claude, &argv(&["claude", "--resume", "abc"])));
    assert!(interactive(Harness::Claude, &argv(&["claude"])));
}

#[test]
fn should_keep_a_claude_whose_prompt_text_contains_p_as_a_value() {
    assert!(interactive(Harness::Claude, &argv(&["claude", "--resume", "x -p y"])));
}

#[test]
fn should_keep_an_interactive_codex_when_no_subcommand_is_given() {
    assert!(interactive(Harness::Codex, &argv(&["codex", "--model", "x"])));
    assert!(interactive(Harness::Codex, &argv(&["codex"])));
}
