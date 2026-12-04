use switchboard::{
    Harness,
    codex::titles::title_events,
    model::events::{Event, EventKind},
    model::live::Target,
    model::location::Location,
    model::status::Status,
    nav::{PaneSample, PaneTitle},
    process::ProcessKey,
};

fn codex(pid: i32, session: Option<&str>) -> Target {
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
        session: session.map(Into::into),
        observed_at: 0,
        status: Status::Working,
        suspended: false,
        status_since: 0,
        harness: Harness::Codex,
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

fn sample(ok: bool, titles: &[(i32, &str)]) -> PaneSample {
    let mut sample = PaneSample::empty();
    sample.sampled_at = 5_000;
    sample.ok = ok;
    for (tty, title) in titles {
        sample.titles.insert(
            Location::Tty(*tty),
            PaneTitle {
                pane: format!("pane{tty}"),
                title: (*title).into(),
            },
        );
    }
    sample
}

fn title(event: &Event) -> &switchboard::model::events::BlockSighting {
    let EventKind::BlockSighting(title) = &event.kind else {
        panic!("expected a title event");
    };
    title
}

#[test]
fn should_send_a_title_event_with_no_blocked_state_when_the_pane_sample_failed() {
    let events = title_events(&[codex(7, Some("s"))], &sample(false, &[]));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].at, 5_000);
    assert_eq!(title(&events[0]).pane, "");
    assert_eq!(title(&events[0]).blocked, None);
}

#[test]
fn should_send_a_title_event_with_no_blocked_state_when_the_pane_is_not_in_the_sample() {
    let events = title_events(
        &[codex(7, Some("s"))],
        &sample(true, &[(8, "Action Required")]),
    );
    assert_eq!(title(&events[0]).pane, "");
    assert_eq!(title(&events[0]).blocked, None);
}

#[test]
fn should_report_blocked_when_the_pane_title_asks_for_action() {
    let events = title_events(
        &[codex(7, Some("s"))],
        &sample(true, &[(7, "Action Required")]),
    );
    assert_eq!(title(&events[0]).pane, "pane7");
    assert_eq!(title(&events[0]).blocked, Some(true));
}

#[test]
fn should_send_an_event_for_every_codex_session_when_the_sample_arrives() {
    let mut claude = codex(9, Some("c"));
    claude.harness = Harness::Claude;
    let targets = [
        codex(7, Some("a")),
        codex(8, Some("b")),
        claude,
        codex(10, None),
    ];
    let events = title_events(&targets, &sample(true, &[(7, "idle"), (8, "")]));
    let sessions: Vec<&str> = events.iter().map(|e| title(e).session.as_str()).collect();
    assert_eq!(sessions, ["a", "b"]);
    assert_eq!(title(&events[0]).blocked, Some(false));
    assert_eq!(title(&events[1]).blocked, None);
}
