use switchboard::{Harness, process};

fn args(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| word.to_string()).collect()
}

#[test]
fn should_match_claude_when_argv0_names_it_and_comm_is_a_version() {
    let argv = args(&["claude", "--resume"]);
    assert_eq!(Harness::from_argv0(&argv), Some(Harness::Claude));
}

#[test]
fn should_match_by_the_basename_when_argv0_is_a_path() {
    let argv = args(&["/Users/me/.local/bin/codex", "resume"]);
    assert_eq!(Harness::from_argv0(&argv), Some(Harness::Codex));
}

#[test]
fn should_match_nothing_when_argv0_is_a_shell_or_missing() {
    assert_eq!(Harness::from_argv0(&args(&["zsh"])), None);
    assert_eq!(Harness::from_argv0(&args(&["-zsh"])), None);
    assert_eq!(Harness::from_argv0(&args(&["node", "claude"])), None);
    assert_eq!(Harness::from_argv0(&[]), None);
}

#[test]
fn should_identify_the_harness_by_comm_without_reading_argv_when_comm_matches() {
    let (harness, custom, argv) = process::identify(i32::MAX, "claude", &[]).unwrap();
    assert_eq!(harness, Harness::Claude);
    assert!(custom.is_none());
    assert!(argv.is_none());
}

#[test]
fn should_identify_nothing_when_comm_is_a_shell_and_the_pid_is_gone() {
    assert!(process::identify(i32::MAX, "zsh", &[]).is_none());
}
