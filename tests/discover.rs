use switchboard::{Harness, process::interactive};

fn argv(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

#[test]
fn should_keep_claude_print_mode() {
    assert!(interactive(Harness::Claude, &argv(&["claude", "-p", "hi"])));
    assert!(interactive(Harness::Claude, &argv(&["claude", "--print", "hi"])));
    assert!(interactive(Harness::Claude, &argv(&["claude", "--model", "x", "-p"])));
}

#[test]
fn should_keep_claude_print_mode_when_the_prompt_names_a_subcommand() {
    assert!(interactive(Harness::Claude, &argv(&["claude", "-p", "doctor"])));
    assert!(interactive(Harness::Claude, &argv(&["claude", "mcp", "--print"])));
}

#[test]
fn should_skip_claude_print_mode_when_a_daemon_flag_is_present() {
    assert!(!interactive(Harness::Claude, &argv(&["claude", "-p", "hi", "--daemon"])));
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

fn aider() -> switchboard::harness::Custom {
    let (customs, skipped) = switchboard::harness::parse_customs("aider aider --message -m\n");
    assert!(skipped.is_empty());
    customs.into_iter().next().unwrap()
}

#[test]
fn should_treat_a_custom_process_as_non_interactive_when_any_argument_equals_a_listed_word() {
    assert!(!aider().interactive(&argv(&["aider", "--message", "hi"])));
    assert!(!aider().interactive(&argv(&["aider", "-m", "x"])));
}

#[test]
fn should_treat_a_custom_process_as_interactive_when_no_argument_matches() {
    assert!(aider().interactive(&argv(&["aider"])));
    assert!(aider().interactive(&argv(&["aider", "--model", "x"])));
    assert!(aider().interactive(&argv(&["aider", "--message hi"])));
    assert!(aider().interactive(&argv(&["--message"])));
}

#[test]
fn should_treat_a_custom_process_as_non_interactive_when_it_runs_with_a_daemon_word() {
    assert!(!aider().interactive(&argv(&["aider", "--daemon"])));
    assert!(!aider().interactive(&argv(&["aider", "--daemonize"])));
    assert!(!aider().interactive(&argv(&["aider", "app-server"])));
}
