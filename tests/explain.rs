use switchboard::model::status::Status;
use switchboard::model::tasks::Classifier;
use switchboard::{
    Harness, Process, explain,
    model::agents::Agent,
    model::events::{Action, Hook},
    model::ingest::Query,
    model::spans::Spans,
    view::History,
};

fn hook(writer: &str, action: Action, call: Option<&str>) -> Hook {
    Hook {
        key: None,
        session: "s".into(),
        writer: writer.into(),
        correlation: call.map(str::to_owned),
        action,
        user_input: false,
        label: None,
        tool: None,
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    }
}

fn agent(pid: i32, starttime: u64, at: i64) -> Agent {
    Agent::new(
        Process {
            pid,
            ppid: 1,
            tty: 1,
            harness: Harness::Claude,
            cwd: Some("/work/demo".into()),
            state: switchboard::sys::ProcState::Sleeping,
            starttime,
            boot: 1,
            parent: None,
        },
        at,
    )
}

fn agreed(spans: &Spans) {
    assert_eq!(spans.explain().status, spans.status());
}

#[test]
fn should_name_no_evidence_when_nothing_is_open() {
    let spans = Spans::default();
    let e = spans.explain();
    assert_eq!(e.status, Status::Unknown);
    assert!(e.deciding.is_none());
    agreed(&spans);
}

#[test]
fn should_decide_by_the_root_run_when_only_it_is_open() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1000);
    let e = spans.explain();
    let deciding = e.deciding.unwrap();
    assert_eq!(
        (deciding.kind, deciding.status, deciding.start),
        ("activity", Status::Working, 1000)
    );
    agreed(&spans);
}

#[test]
fn should_let_attention_win_and_list_the_run_as_lost_when_both_are_open() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1000);
    spans.apply(&hook("", Action::AttentionRaise, Some("call-1")), 2000);
    let e = spans.explain();
    let deciding = e.deciding.unwrap();
    assert_eq!((deciding.kind, deciding.start), ("attention", 2000));
    assert_eq!(deciding.correlation.as_deref(), Some("call-1"));
    assert_eq!(e.rest.len(), 1);
    assert_eq!(e.rest[0].kind, "activity");
    agreed(&spans);
}

#[test]
fn should_let_herdr_win_over_attention_when_the_pane_is_owned() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::AttentionRaise, Some("c")), 1000);
    spans.set_claim("herdr", Some(Status::Working), 1500);
    let e = spans.explain();
    assert_eq!(e.deciding.unwrap().kind, "herdr");
    assert_eq!(e.status, Status::Working);
    assert_eq!(e.rest[0].kind, "attention");
    agreed(&spans);
}

#[test]
fn should_report_delegating_when_only_a_child_is_open() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1000);
    spans.apply(&hook("child", Action::AttentionRaise, Some("c")), 1500);
    spans.apply(&hook("child", Action::AttentionClear, Some("c")), 1600);
    spans.apply(&hook("child", Action::RunStart, None), 1700);
    spans.apply(&hook("", Action::RunEnd, None), 1800);
    let e = spans.explain();
    assert_eq!(e.status, Status::Delegating);
    assert_eq!(e.deciding.unwrap().writer, "child");
    agreed(&spans);
}

#[test]
fn should_report_limited_and_idle_in_order_when_a_run_hit_the_cap() {
    let mut spans = Spans::default();
    spans.apply(&hook("", Action::RunStart, None), 1000);
    spans.apply(&hook("", Action::RunLimited, None), 2000);
    let e = spans.explain();
    assert_eq!(e.deciding.unwrap().kind, "usage limit");
    assert_eq!(e.rest[0].kind, "idle");
    agreed(&spans);
}

#[test]
fn should_print_the_deciding_evidence_age_and_losers_when_reporting() {
    let mut agent = agent(42, 1, 0);
    agent.spans.apply(&hook("", Action::RunStart, None), 1000);
    agent
        .spans
        .apply(&hook("", Action::AttentionRaise, Some("c1")), 61_000);
    let text = explain::report(&agent, 181_000);
    assert!(text.starts_with("pid 42 claude demo claude\n"), "{text}");
    assert!(text.contains("status: permission for 2m\n"), "{text}");
    assert!(
        text.contains("decided by: attention writer=root call=c1 votes permission opened 2m ago\n"),
        "{text}"
    );
    assert!(
        text.contains("lost:\n  activity writer=root votes working opened 3m ago\n"),
        "{text}"
    );
}

#[test]
fn should_list_agreeing_evidence_apart_from_losers() {
    let mut agent = agent(42, 1, 0);
    agent
        .spans
        .apply(&hook("", Action::AttentionRaise, Some("a")), 1000);
    agent
        .spans
        .apply(&hook("", Action::AttentionRaise, Some("b")), 2000);
    let text = explain::report(&agent, 10_000);
    assert!(
        text.contains("agrees:\n  attention writer=root call=b"),
        "{text}"
    );
    assert!(!text.contains("lost:"), "{text}");
}

#[test]
fn should_say_no_open_evidence_when_the_session_is_quiet() {
    let text = explain::report(&agent(42, 1, 0), 10);
    assert!(
        text.contains("status: unknown\ndecided by: no open evidence\n"),
        "{text}"
    );
}

#[test]
fn should_strip_control_characters_when_a_title_is_hostile() {
    let mut agent = agent(42, 1, 0);
    agent.title = "a\u{1b}[31mred\nline".into();
    let text = explain::report(&agent, 10);
    assert!(!text.contains('\u{1b}'));
    assert_eq!(
        text.lines().next().unwrap(),
        "pid 42 claude demo a [31mred line"
    );
}

#[test]
fn should_pick_the_live_session_when_a_pid_was_reused() {
    let mut old = agent(42, 1, 100);
    old.ended_at = Some(200);
    let live = agent(42, 2, 50);
    let history = History {
        version: 1,
        generated_at: 0,
        agents: vec![old, live, agent(43, 1, 0)],
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    };
    assert_eq!(
        explain::pick(&history, 42)
            .unwrap()
            .process()
            .unwrap()
            .starttime,
        2
    );
    assert!(explain::pick(&history, 99).is_none());
}

async fn store(history: Option<History>) -> tokio::sync::mpsc::Sender<Query> {
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Query>(2);
    tokio::spawn(async move {
        while let Some(query) = rx.recv().await {
            if let Some(history) = history.as_ref() {
                let _ = query.reply.send(History {
                    version: history.version,
                    generated_at: 0,
                    agents: history.agents.clone(),
                    usage: Vec::new(),
                    activity: Vec::new(),
                    focus: Vec::new(),
                });
            }
        }
    });
    tx
}

#[tokio::test]
async fn should_answer_through_the_store_when_the_pid_exists() {
    let history = History {
        version: 1,
        generated_at: 0,
        agents: vec![agent(42, 1, 0)],
        usage: Vec::new(),
        activity: Vec::new(),
        focus: Vec::new(),
    };
    let tx = store(Some(history)).await;
    assert!(
        explain::run(&tx, "42", &Classifier::default())
            .await
            .starts_with("pid 42 ")
    );
    assert_eq!(
        explain::run(&tx, " 42 ", &Classifier::default())
            .await
            .lines()
            .count(),
        4
    );
    assert_eq!(
        explain::run(&tx, "7", &Classifier::default()).await,
        "error: no session with pid 7\n"
    );
}

#[tokio::test]
async fn should_reject_the_request_when_the_pid_is_not_a_number() {
    let tx = store(None).await;
    for bad in ["", "abc", "-", "1 2", "99999999999999"] {
        assert_eq!(
            explain::run(&tx, bad, &Classifier::default()).await,
            "error: usage: explain [--tasks] PID\n"
        );
    }
}

#[tokio::test]
async fn should_fail_cleanly_when_the_store_is_gone() {
    let tx = store(None).await;
    assert_eq!(
        explain::run(&tx, "1", &Classifier::default()).await,
        "error: store unavailable\n"
    );
    let (closed, rx) = tokio::sync::mpsc::channel::<Query>(1);
    drop(rx);
    assert_eq!(
        explain::run(&closed, "1", &Classifier::default()).await,
        "error: store unavailable\n"
    );
}

#[test]
fn should_say_the_idle_came_from_the_pane_title_hint_when_a_hinted_run_end_closed_it() {
    let mut agent = agent(42, 1, 0);
    agent.spans.apply(&hook("", Action::RunStart, None), 1000);
    let mut end = hook("", Action::RunEnd, None);
    end.hint = true;
    agent.spans.apply(&end, 2000);
    let text = explain::report(&agent, 10_000);
    assert!(text.contains("pane title idle hint"), "{text}");
}

#[test]
fn should_drop_the_hint_note_when_the_root_starts_a_new_run() {
    let mut agent = agent(42, 1, 0);
    agent.spans.apply(&hook("", Action::RunStart, None), 1000);
    let mut end = hook("", Action::RunEnd, None);
    end.hint = true;
    agent.spans.apply(&end, 2000);
    agent.spans.apply(&hook("", Action::RunStart, None), 3000);
    let text = explain::report(&agent, 10_000);
    assert!(!text.contains("pane title idle hint"), "{text}");
}
