mod common;

use switchboard::{Harness, Process, model::agents::Agent};

fn process(cwd: &str) -> Process {
    Process {
        pid: 42,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some(cwd.into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 7,
        boot: 1,
        parent: None,
    }
}

#[test]
fn should_use_the_override_short_name_when_discovery_finds_a_listed_cwd() {
    let file = common::scratch(format!(
        "switchboard-agent-names-{}.json",
        std::process::id()
    ));
    std::fs::write(
        &file,
        br#"{"/home/user/Projects/switchboard": {"short": "sb"}}"#,
    )
    .unwrap();
    // SAFETY: the only test in this binary, so nothing else reads the environment.
    unsafe { std::env::set_var("SWITCHBOARD_PROJECTS", &file) };
    assert_eq!(
        Agent::new(process("/home/user/Projects/switchboard/src"), 1).project,
        "sb"
    );
    assert_eq!(
        Agent::new(process("/home/user/Projects/other"), 1).project,
        "other"
    );
    std::fs::remove_file(&file).unwrap();
    assert_eq!(
        Agent::new(process("/home/user/Projects/switchboard"), 1).project,
        "switchboard"
    );
}
