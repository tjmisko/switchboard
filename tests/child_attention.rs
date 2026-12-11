use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, ChildObservation, Event, EventKind, Hook},
    model::spans::Spans,
    model::workflows::Worker,
};

const SESSION: &str = "00000000-0000-4000-8000-0000000000c1";
const WORKER: &str = "a75eb31e2df3d61db";
const WORKFLOW: &str = "wf_485202e9-a31";
const WORKER_START: i64 = 1794398793150;
const DENIED_CALL: &str = "toolu_01W5YWw6aAPX4GTr7tSNbmaK";
const DENIED_CALL_START: i64 = 1794399687513;
const RAISE: i64 = 1794399687602;
const NEXT_CALL_START: i64 = 1794399819712;
const LAST_TRANSCRIPT_LINE: i64 = 1794400232522;
const SUBAGENT_STOP: i64 = 1794400232606;

fn process() -> Process {
    Process {
        pid: 2355043,
        ppid: 1,
        tty: 1,
        harness: Harness::Claude,
        cwd: Some("/tmp/project".into()),
        state: switchboard::sys::ProcState::Sleeping,
        starttime: 6249439,
        boot: 1,
        parent: None,
    }
}

fn hook(writer: &str, action: Action, call: Option<&str>, tool: Option<&str>) -> Hook {
    Hook {
        key: Some(process().process_key().into()),
        session: SESSION.into(),
        writer: writer.into(),
        correlation: call.map(String::from),
        action,
        user_input: false,
        label: None,
        tool: tool.map(String::from),
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    }
}

fn at(at: i64, hook: Hook) -> Event {
    Event {
        at,
        kind: EventKind::Hook(hook),
    }
}

fn worker_seen(at: i64, last_activity: i64, ended: bool) -> Event {
    Event {
        at,
        kind: EventKind::WorkerObserved {
            child: ChildObservation {
                key: process().process_key().into(),
                session: SESSION.into(),
                id: WORKER.into(),
                label: "workflow-subagent".into(),
                start: WORKER_START,
                last_activity,
                end: ended.then_some(last_activity),
                blocking: false,
                in_flight: false,
                kind: switchboard::model::events::ChildKind::Plain,
            },
            worker: Worker {
                session: SESSION.into(),
                id: WORKER.into(),
                workflow: WORKFLOW.into(),
                description: "P6:implement".into(),
                phase: "P6 Canvas".into(),
            },
        },
    }
}

fn board() -> Switchboard {
    let mut board = Switchboard::new();
    board.apply(Event {
        at: WORKER_START - 10_000,
        kind: EventKind::ProcessDetect(process()),
    });
    board.apply(at(
        WORKER_START - 5_000,
        hook("", Action::RunStart, None, None),
    ));
    board.apply(worker_seen(WORKER_START + 100, WORKER_START, false));
    board
}

fn raise_denied_call(board: &mut Switchboard) {
    board.apply(at(
        DENIED_CALL_START,
        hook(WORKER, Action::ToolStart, Some(DENIED_CALL), Some("Bash")),
    ));
    board.apply(at(
        RAISE,
        hook(WORKER, Action::AttentionRaise, None, Some("Bash")),
    ));
}

fn open_worker_attention(board: &Switchboard) -> usize {
    let agent = board.agents().next().unwrap();
    agent
        .spans
        .attention
        .iter()
        .filter(|s| s.writer == WORKER && s.end.is_none())
        .count()
}

fn status(board: &Switchboard) -> Status {
    board.agents().next().unwrap().spans.status()
}

#[test]
fn should_hold_the_worker_red_when_its_call_is_waiting_on_permission() {
    let mut board = board();
    raise_denied_call(&mut board);
    assert_eq!(open_worker_attention(&board), 1);
    assert_eq!(status(&board), Status::Permission);
}

#[test]
fn should_clear_the_red_when_a_safety_denied_worker_finishes_without_any_clear_hook() {
    let mut board = board();
    raise_denied_call(&mut board);
    let calls = [
        (
            "toolu_01WW8jYpjEBkogHdstRdTkTp",
            "Bash",
            NEXT_CALL_START,
            1794399862788,
        ),
        (
            "toolu_01RQY5ZBEhmrdxbCgX22ukf6",
            "Bash",
            1794399867496,
            1794399889588,
        ),
        (
            "toolu_01ADBRiHd7kWdWJJwCJDtB6Z",
            "Read",
            1794399988352,
            1794399988478,
        ),
        (
            "toolu_01UAeMQZdYkcfA4o5TkXXZPq",
            "Bash",
            1794400199803,
            1794400209206,
        ),
        (
            "toolu_01AQsM6i1fyUTvtd9rf8iNEa",
            "StructuredOutput",
            1794400232497,
            1794400232517,
        ),
    ];
    for (call, tool, start, clear) in calls {
        board.apply(at(
            start,
            hook(WORKER, Action::ToolStart, Some(call), Some(tool)),
        ));
        board.apply(at(
            clear,
            hook(WORKER, Action::AttentionClear, Some(call), Some(tool)),
        ));
    }
    board.apply(at(SUBAGENT_STOP, hook(WORKER, Action::Rescan, None, None)));
    board.apply(worker_seen(SUBAGENT_STOP + 200, LAST_TRANSCRIPT_LINE, true));
    board.apply(Event {
        at: SUBAGENT_STOP + 8 * 3_600_000,
        kind: EventKind::Tick,
    });
    assert_eq!(open_worker_attention(&board), 0);
    assert_ne!(status(&board), Status::Permission);
}

#[test]
fn should_close_the_worker_red_at_its_next_tool_start() {
    let mut board = board();
    raise_denied_call(&mut board);
    board.apply(at(
        NEXT_CALL_START,
        hook(WORKER, Action::ToolStart, Some("toolu_next"), Some("Bash")),
    ));
    assert_eq!(open_worker_attention(&board), 0);
    let agent = board.agents().next().unwrap();
    let span = agent
        .spans
        .attention
        .iter()
        .find(|s| s.writer == WORKER)
        .unwrap();
    assert_eq!(span.end, Some(NEXT_CALL_START));
}

#[test]
fn should_close_the_worker_red_when_its_end_is_seen_with_a_transcript_time_older_than_the_last_hook()
 {
    let mut board = board();
    raise_denied_call(&mut board);
    board.apply(at(SUBAGENT_STOP, hook(WORKER, Action::Rescan, None, None)));
    board.apply(worker_seen(SUBAGENT_STOP + 200, LAST_TRANSCRIPT_LINE, true));
    assert_eq!(open_worker_attention(&board), 0);
    let agent = board.agents().next().unwrap();
    let span = agent
        .spans
        .attention
        .iter()
        .find(|s| s.writer == WORKER)
        .unwrap();
    assert_eq!(span.end, Some(LAST_TRANSCRIPT_LINE));
    assert!(agent.spans.children[WORKER].ended);
}

#[test]
fn should_not_move_the_child_last_activity_back_when_its_end_carries_an_older_time() {
    let mut board = board();
    board.apply(at(SUBAGENT_STOP, hook(WORKER, Action::Rescan, None, None)));
    board.apply(worker_seen(SUBAGENT_STOP + 200, LAST_TRANSCRIPT_LINE, true));
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.spans.children[WORKER].last_activity, SUBAGENT_STOP);
}

#[test]
fn should_not_move_the_child_last_activity_back_when_an_unfinished_observation_is_older_than_a_hook()
 {
    let mut board = board();
    board.apply(at(SUBAGENT_STOP, hook(WORKER, Action::Rescan, None, None)));
    board.apply(worker_seen(
        SUBAGENT_STOP + 200,
        LAST_TRANSCRIPT_LINE,
        false,
    ));
    let agent = board.agents().next().unwrap();
    assert_eq!(agent.spans.children[WORKER].last_activity, SUBAGENT_STOP);
    assert!(!agent.spans.children[WORKER].ended);
}

#[test]
fn should_keep_the_first_end_when_a_second_ended_observation_is_older() {
    let mut board = board();
    board.apply(worker_seen(
        LAST_TRANSCRIPT_LINE + 1,
        LAST_TRANSCRIPT_LINE,
        true,
    ));
    board.apply(worker_seen(
        LAST_TRANSCRIPT_LINE + 2,
        LAST_TRANSCRIPT_LINE - 1_000,
        true,
    ));
    let agent = board.agents().next().unwrap();
    let span = agent
        .spans
        .activity
        .iter()
        .find(|s| s.writer == WORKER && s.correlation.as_deref() == Some("artifact"))
        .unwrap();
    assert_eq!(span.end, Some(LAST_TRANSCRIPT_LINE));
}

fn child(writer: &str, action: Action, call: &str) -> Hook {
    Hook {
        key: None,
        session: "s".into(),
        writer: writer.into(),
        correlation: Some(call.into()),
        action,
        user_input: false,
        label: None,
        tool: Some("Bash".into()),
        hint: false,
        model: None,
        provider: None,
        agent_type: None,
    }
}

#[test]
fn should_keep_a_child_red_when_a_different_child_starts_a_tool() {
    let mut spans = Spans::default();
    spans.apply(&child("a", Action::AttentionRaise, "t1"), 100);
    spans.apply(&child("b", Action::ToolStart, "t2"), 200);
    assert_eq!(
        spans.attention.iter().filter(|s| s.end.is_none()).count(),
        1
    );
    assert_eq!(spans.status(), Status::Permission);
}

#[test]
fn should_keep_the_root_red_when_a_child_starts_a_tool() {
    let mut spans = Spans::default();
    spans.apply(&child("", Action::AttentionRaise, "t1"), 100);
    spans.apply(&child("a", Action::ToolStart, "t2"), 200);
    assert_eq!(
        spans.attention.iter().filter(|s| s.end.is_none()).count(),
        1
    );
    assert_eq!(spans.status(), Status::Permission);
}

#[test]
fn should_keep_a_child_red_when_its_tool_start_arrives_with_an_earlier_time() {
    let mut spans = Spans::default();
    spans.apply(&child("a", Action::AttentionRaise, "t1"), 200);
    spans.apply(&child("a", Action::ToolStart, "t2"), 100);
    assert_eq!(
        spans.attention.iter().filter(|s| s.end.is_none()).count(),
        1
    );
}

#[test]
fn should_not_open_a_child_run_when_a_child_tool_start_closes_its_red() {
    let mut spans = Spans::default();
    spans.apply(&child("", Action::RunEnd, "x"), 50);
    spans.apply(&child("a", Action::AttentionRaise, "t1"), 100);
    assert!(spans.apply(&child("a", Action::ToolStart, "t2"), 200));
    assert!(
        !spans
            .activity
            .iter()
            .any(|s| s.writer.is_empty() && s.end.is_none())
    );
}
