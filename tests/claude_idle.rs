use std::time::{Duration, Instant};
use switchboard::{
    claude::idle::{IdleHints, idle_hint},
    model::location::Location,
};

const WORKING: switchboard::model::status::Status = switchboard::model::status::Status::Working;
const SECS: Duration = Duration::from_secs(1);

#[test]
fn should_ignore_spinner_frames_and_empty_titles() {
    for title in [
        "◐ task", "◓ task", "◑ task", "◒ task", "✢ x", "✶ x", "✻ x", "✽ x", "· x", "", "   ",
    ] {
        assert!(!idle_hint(title), "{title:?}");
    }
    assert!(idle_hint("✳ task"));
    assert!(idle_hint("  ✳ task"));
}

#[test]
fn should_not_act_on_one_idle_sample() {
    let mut hints = IdleHints::default();
    let t0 = Instant::now();
    assert!(!hints.observe(Location::Tty(7), true, WORKING, 0, t0, 100_000));
}

#[test]
fn should_end_a_working_run_after_15_s_of_the_idle_title() {
    let mut hints = IdleHints::default();
    let t0 = Instant::now();
    assert!(!hints.observe(Location::Tty(7), true, WORKING, 0, t0, 100_000));
    assert!(!hints.observe(Location::Tty(7), true, WORKING, 0, t0 + 14 * SECS, 114_000));
    assert!(hints.observe(Location::Tty(7), true, WORKING, 0, t0 + 15 * SECS, 115_000));
}

#[test]
fn should_not_act_when_the_run_is_younger_than_15_s() {
    let mut hints = IdleHints::default();
    let t0 = Instant::now();
    hints.observe(Location::Tty(7), true, WORKING, 110_000, t0, 111_000);
    assert!(!hints.observe(
        Location::Tty(7),
        true,
        WORKING,
        110_000,
        t0 + 15 * SECS,
        124_000
    ));
    assert!(hints.observe(
        Location::Tty(7),
        true,
        WORKING,
        110_000,
        t0 + 16 * SECS,
        125_000
    ));
}

#[test]
fn should_not_act_while_a_permission_is_open() {
    let mut hints = IdleHints::default();
    let t0 = Instant::now();
    hints.observe(
        Location::Tty(7),
        true,
        switchboard::model::status::Status::Permission,
        0,
        t0,
        100_000,
    );
    assert!(!hints.observe(
        Location::Tty(7),
        true,
        switchboard::model::status::Status::Permission,
        0,
        t0 + 30 * SECS,
        130_000
    ));
    assert!(!hints.observe(
        Location::Tty(7),
        true,
        switchboard::model::status::Status::Delegating,
        0,
        t0 + 31 * SECS,
        131_000
    ));
}

#[test]
fn should_not_repeat_the_hint_for_the_same_status_since() {
    let mut hints = IdleHints::default();
    let t0 = Instant::now();
    hints.observe(Location::Tty(7), true, WORKING, 0, t0, 100_000);
    assert!(hints.observe(Location::Tty(7), true, WORKING, 0, t0 + 15 * SECS, 115_000));
    assert!(!hints.observe(Location::Tty(7), true, WORKING, 0, t0 + 17 * SECS, 117_000));
    assert!(hints.observe(
        Location::Tty(7),
        true,
        WORKING,
        100_000,
        t0 + 40 * SECS,
        140_000
    ));
}

#[test]
fn should_restart_the_clock_when_a_spinner_frame_interrupts_the_idle_title() {
    let mut hints = IdleHints::default();
    let t0 = Instant::now();
    hints.observe(Location::Tty(7), true, WORKING, 0, t0, 100_000);
    hints.observe(Location::Tty(7), false, WORKING, 0, t0 + 10 * SECS, 110_000);
    assert!(!hints.observe(Location::Tty(7), true, WORKING, 0, t0 + 16 * SECS, 116_000));
    assert!(hints.observe(Location::Tty(7), true, WORKING, 0, t0 + 31 * SECS, 131_000));
}

#[test]
fn should_forget_a_tty_when_its_route_is_gone() {
    let mut hints = IdleHints::default();
    let t0 = Instant::now();
    hints.observe(Location::Tty(7), true, WORKING, 0, t0, 100_000);
    hints.retain(|_| false);
    assert!(!hints.observe(Location::Tty(7), true, WORKING, 0, t0 + 20 * SECS, 120_000));
}

mod sample {
    use super::*;
    use switchboard::{
        claude::idle::hint_events,
        model::events::{Action, EventKind},
        model::live::{LiveView, Target},
        model::status::Status,
        nav::{PaneSample, PaneTitle},
        process::ProcessKey,
    };

    fn claude(pid: i32) -> Target {
        Target {
            key: ProcessKey {
                pid,
                starttime: 1,
                boot: 1,
            }
            .into(),
            location: Some(Location::Tty(pid)),
            title: String::new(),
            project: String::new(),
            session: Some("s".into()),
            observed_at: 0,
            status: Status::Working,
            suspended: false,
            status_since: 0,
            harness: switchboard::Harness::Claude,
            cwd: None,
            children: 0,
            children_seen: 0,
            place: None,
            provider: None,
            model: None,
            subagents: Vec::new(),
            waiting_on: Vec::new(),
            services: Vec::new(),
            parent: None,
        }
    }

    fn view(targets: Vec<Target>) -> LiveView {
        LiveView {
            version: 1,
            generated_at: 0,
            targets,
            omitted: 0,
        }
    }

    fn sample(ok: bool, title: &str) -> PaneSample {
        let mut sample = PaneSample::empty();
        sample.ok = ok;
        if ok {
            sample.titles.insert(
                Location::Tty(7),
                PaneTitle {
                    pane: "pane".into(),
                    title: title.into(),
                },
            );
        }
        sample
    }

    #[test]
    fn should_send_one_idle_hint_when_a_claude_pane_shows_the_idle_mark_for_fifteen_seconds() {
        let mut hints = IdleHints::default();
        let (view, idle) = (view(vec![claude(7)]), sample(true, "✳ task"));
        let t0 = Instant::now();
        assert!(hint_events(&mut hints, &view, &idle, t0, 100_000).is_empty());
        assert!(hint_events(&mut hints, &view, &idle, t0 + 14 * SECS, 114_000).is_empty());
        let sent = hint_events(&mut hints, &view, &idle, t0 + 15 * SECS, 115_000);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, Location::Tty(7));
        assert_eq!(sent[0].1.at, 115_000);
        let EventKind::Hook(hook) = &sent[0].1.kind else {
            panic!("expected a hook event");
        };
        assert!(hook.hint);
        assert_eq!(hook.action, Action::RunEnd);
        assert_eq!(hook.session, "s");
        assert!(hint_events(&mut hints, &view, &idle, t0 + 17 * SECS, 117_000).is_empty());
    }

    #[test]
    fn should_send_no_hint_when_the_pane_sample_failed() {
        let mut hints = IdleHints::default();
        let view = view(vec![claude(7)]);
        let t0 = Instant::now();
        hint_events(&mut hints, &view, &sample(true, "✳ task"), t0, 100_000);
        let failed = sample(false, "");
        assert!(hint_events(&mut hints, &view, &failed, t0 + 20 * SECS, 120_000).is_empty());
    }

    #[test]
    fn should_send_no_hint_when_the_target_is_not_a_claude_session() {
        let mut hints = IdleHints::default();
        let mut codex = claude(7);
        codex.harness = switchboard::Harness::Codex;
        let (view, idle) = (view(vec![codex]), sample(true, "✳ task"));
        let t0 = Instant::now();
        hint_events(&mut hints, &view, &idle, t0, 100_000);
        assert!(hint_events(&mut hints, &view, &idle, t0 + 20 * SECS, 120_000).is_empty());
    }

    #[test]
    fn should_allow_a_resend_when_the_hint_was_unsent() {
        let mut hints = IdleHints::default();
        let (view, idle) = (view(vec![claude(7)]), sample(true, "✳ task"));
        let t0 = Instant::now();
        hint_events(&mut hints, &view, &idle, t0, 100_000);
        assert_eq!(
            hint_events(&mut hints, &view, &idle, t0 + 15 * SECS, 115_000).len(),
            1
        );
        hints.unsend(Location::Tty(7));
        assert_eq!(
            hint_events(&mut hints, &view, &idle, t0 + 16 * SECS, 116_000).len(),
            1
        );
    }
}
