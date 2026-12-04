//! The single owner and single writer of the board.

#[cfg(feature = "attention")]
use crate::model::{
    events::Action,
    operator::{Known, Operator, OperatorInput, OperatorRules, Who},
};
use crate::{
    history::{Edge, History},
    model::agents::AgentKey,
    model::events::{Event, EventKind},
    model::live::LiveView,
    model::switchboard::Switchboard,
    process, report,
};
use std::{io, sync::Arc};
use tokio::sync::{mpsc, oneshot, watch};

const ENDED_GRACE_MS: i64 = 60_000;

pub struct Query {
    pub window: crate::view::Window,
    pub reply: oneshot::Sender<crate::view::History>,
    #[cfg(feature = "attention")]
    pub operator: Option<oneshot::Sender<crate::stored::LiveTail>>,
}

impl Query {
    pub fn new(window: crate::view::Window, reply: oneshot::Sender<crate::view::History>) -> Self {
        Self {
            window,
            reply,
            #[cfg(feature = "attention")]
            operator: None,
        }
    }
}

pub async fn run(
    board: Switchboard,
    rx: mpsc::Receiver<Event>,
    views: watch::Sender<Arc<LiveView>>,
    queries: mpsc::Receiver<Query>,
    rescan: Arc<tokio::sync::Notify>,
    history: History,
    customs: &'static [crate::harness::Custom],
) -> io::Result<()> {
    let still_live = crate::harness::Harness::still_live;
    run_with(
        board, rx, views, queries, rescan, history, customs, still_live,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn run_with(
    mut board: Switchboard,
    mut rx: mpsc::Receiver<Event>,
    views: watch::Sender<Arc<LiveView>>,
    mut queries: mpsc::Receiver<Query>,
    rescan: Arc<tokio::sync::Notify>,
    mut history: History,
    customs: &'static [crate::harness::Custom],
    still_live: fn(crate::harness::Harness, process::ProcessKey) -> bool,
) -> io::Result<()> {
    #[cfg(feature = "attention")]
    {
        board.operator = Operator::new(operator_rules());
    }
    let mut reconciliation = Vec::new();
    let mut heard = report::Heard::new();
    let started = chrono::Utc::now().timestamp_millis();
    for agent in board.agents().filter(|a| a.ended_at.is_none()) {
        match agent.key() {
            key @ AgentKey::Reported { .. } => {
                heard.insert(key, started);
            }
            AgentKey::Process(key) => {
                if key.boot != process::boot_id() || process::definitely_dead(key) {
                    reconciliation.push(Event::now(EventKind::ProcessDeath(key)));
                }
            }
        }
    }
    apply(
        &mut board,
        reconciliation,
        &mut heard,
        &mut history,
        &rescan,
        chrono::Utc::now().timestamp_millis(),
    );
    let mut version = 1;
    let mut generated_at = chrono::Utc::now().timestamp_millis();
    views.send_replace(Arc::new(LiveView::new(
        &board,
        version,
        chrono::Utc::now().timestamp_millis(),
    )));
    loop {
        let first = tokio::select! {
            event = rx.recv() => match event {
                Some(event) => event,
                None => {
                    tokio::task::spawn_blocking(move || history.close())
                        .await
                        .map_err(io::Error::other)?;
                    return Ok(());
                }
            },
            Some(query) = queries.recv() => {
                let agents = board.agents().filter(|a| a.observed_at < query.window.end && a.ended_at.is_none_or(|end| end > query.window.start)).cloned().collect();
                let edges = history.edges_around(query.window.start, query.window.end);
                let _ = query.reply.send(crate::view::History { version, generated_at, agents, usage: Vec::new(), activity: edges.activity, focus: edges.focus });
                #[cfg(feature = "attention")]
                if let Some(operator) = query.operator {
                    let mut rows = history.operator_recent();
                    rows.extend(board.operator.open_tail(chrono::Utc::now().timestamp_millis()));
                    let readers = history.readers_recent();
                    let _ = operator.send(crate::stored::LiveTail { operator: rows, readers });
                }
                continue;
            }
        };
        let mut events = vec![first];
        for _ in 1..64 {
            let Ok(event) = rx.try_recv() else {
                break;
            };
            events.push(event);
        }
        let recovered: Vec<_> = events
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::SessionSnapshot(s) => {
                    let harness = board.agents().find(|a| a.key() == s.key)?.harness;
                    s.key.process().map(|key| (s.key, harness, key))
                }
                _ => None,
            })
            .collect();
        if !recovered.is_empty() {
            let valid: std::collections::HashSet<_> = tokio::task::spawn_blocking(move || {
                recovered
                    .into_iter()
                    .filter(|(_, harness, key)| still_live(*harness, *key))
                    .map(|(agent, _, _)| agent)
                    .collect()
            })
            .await
            .map_err(io::Error::other)?;
            events.retain(
                |event| !matches!(&event.kind, EventKind::SessionSnapshot(s) if !valid.contains(&s.key)),
            );
        }
        let unknown: std::collections::HashSet<_> = events
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::Hook(h) => h
                    .key
                    .filter(|key| !board.contains(*key))
                    .and_then(AgentKey::process),
                _ => None,
            })
            .collect();
        if !unknown.is_empty() {
            let found = tokio::task::spawn_blocking(move || {
                unknown
                    .into_iter()
                    .filter_map(|key| process::snapshot(key, customs).map(|p| (key, p)))
                    .collect::<std::collections::HashMap<_, _>>()
            })
            .await
            .map_err(io::Error::other)?;
            let mut found = found;
            let mut expanded = Vec::new();
            for event in events {
                if let EventKind::Hook(h) = &event.kind
                    && let Some(key) = h.key.and_then(AgentKey::process)
                    && let Some(process) = found.remove(&key)
                {
                    expanded.push(Event::now(EventKind::ProcessDetect(process)));
                }
                expanded.push(event);
            }
            events = expanded;
        }
        let mut pending = events.into_iter();
        loop {
            let batch: Vec<_> = pending.by_ref().take(64).collect();
            if batch.is_empty() {
                break;
            }
            let (reports, mut batch): (Vec<_>, Vec<_>) = batch.into_iter().partition(|event| {
                matches!(
                    event.kind,
                    EventKind::Usage(_)
                        | EventKind::ToolCallObserved(_)
                        | EventKind::Activity { .. }
                        | EventKind::Focus(_)
                ) || is_attention_edge(&event.kind)
            });
            #[cfg(feature = "attention")]
            let mut known = false;
            for event in reports {
                #[cfg(feature = "attention")]
                operate(&mut board, &mut history, event.at, &event.kind, &mut known);
                match event.kind {
                    EventKind::Usage(usage) => {
                        batch.push(Event {
                            at: event.at,
                            kind: EventKind::Usage(usage.clone()),
                        });
                        history.usage(event.at, usage);
                    }
                    EventKind::ToolCallObserved(call) => history.tool_call(call),
                    EventKind::Activity { active } => {
                        history.edge(event.at, Edge::Activity(active))
                    }
                    EventKind::Focus(target) => history.edge(event.at, Edge::Focus(target)),
                    #[cfg(feature = "attention")]
                    EventKind::Window(window) => history.edge(event.at, Edge::Window(window)),
                    #[cfg(feature = "attention")]
                    EventKind::Input { active } => history.edge(event.at, Edge::Input(active)),
                    #[cfg(feature = "attention")]
                    EventKind::ReaderAttach {
                        pid,
                        starttime,
                        window,
                        resource,
                        title,
                        agent,
                        session,
                    } => history.edge(
                        event.at,
                        Edge::ReaderAttach {
                            pid,
                            starttime,
                            window,
                            resource,
                            title,
                            agent,
                            session,
                        },
                    ),
                    #[cfg(feature = "attention")]
                    EventKind::ReaderDetach { pid } => {
                        history.edge(event.at, Edge::ReaderDetach { pid })
                    }
                    _ => {}
                }
            }
            if batch.is_empty() {
                tokio::task::yield_now().await;
                continue;
            }
            let (dirty, at) = apply(
                &mut board,
                batch,
                &mut heard,
                &mut history,
                &rescan,
                chrono::Utc::now().timestamp_millis(),
            );
            if dirty {
                version += 1;
                generated_at = at;
                let next = Arc::new(LiveView::new(&board, version, at));
                let changed = {
                    let old = views.borrow();
                    old.targets != next.targets || old.omitted != next.omitted
                };
                if changed {
                    crate::counters::add(&crate::counters::VIEW_PUBLISHES, 1);
                    views.send_replace(next);
                }
            }
            tokio::task::yield_now().await;
        }
        tokio::task::yield_now().await;
    }
}

fn apply(
    board: &mut Switchboard,
    batch: Vec<Event>,
    heard: &mut report::Heard,
    history: &mut History,
    rescan: &tokio::sync::Notify,
    now: i64,
) -> (bool, i64) {
    let mut dirty = false;
    let mut at = 0;
    for event in batch {
        at = at.max(event.at);
        let event = match event.kind {
            EventKind::Provided(provided) => {
                for expanded in report::expand(board, heard, provided, event.at) {
                    dirty |= history.apply(board, expanded);
                }
                continue;
            }
            kind => Event { at: event.at, kind },
        };
        let tick = matches!(event.kind, EventKind::Tick);
        let tick_at = event.at;
        if matches!(&event.kind, EventKind::Hook(h) if h.action == crate::model::events::Action::Rescan)
            || matches!(&event.kind, EventKind::Hook(h) if h.action == crate::model::events::Action::RunEnd
            && h.writer.is_empty()
            && h.key.is_some_and(|key| board.agents().any(|a| {
                a.key() == key && a.harness.rules().rescans_on_run_end
            })))
        {
            rescan.notify_one();
        }
        #[cfg(feature = "attention")]
        {
            if let Some(who) = submit_of(board, &event.kind) {
                feed(board, history, event.at, OperatorInput::Submit(who));
            }
            if tick {
                let mut rows = Vec::new();
                board.operator.tick(tick_at, &mut rows);
                history.operator(rows);
            }
        }
        dirty |= history.apply(board, event);
        if tick {
            for ended in report::stale(board, heard, tick_at) {
                dirty |= history.apply(board, ended);
            }
        }
    }
    let closed = board.take_closed();
    let settled = board.take_settled();
    history.record(settled, closed);
    // Ended agents stay a minute so the writer can flush their rows before they leave memory.
    board.prune(now - ENDED_GRACE_MS);
    (dirty, at)
}

#[cfg(feature = "attention")]
pub fn operator_rules() -> OperatorRules {
    let mut rules = OperatorRules::default();
    let settings = crate::config::dashboard_settings().unwrap_or_default();
    let read = |key: &str, into: &mut i64| {
        if let Some(value) = settings[key].as_i64() {
            *into = value;
        }
    };
    read("switch_engage_ms", &mut rules.switch_engage_ms);
    read("excursion_limit_ms", &mut rules.excursion_limit_ms);
    read("switch_recovery_ms", &mut rules.switch_recovery_ms);
    read("away_after_ms", &mut rules.away_after_ms);
    let offset = chrono::Local::now().offset().local_minus_utc();
    rules.utc_offset_ms = i64::from(offset) * 1000;
    rules
}

#[cfg(feature = "attention")]
fn feed(board: &mut Switchboard, history: &mut History, at: i64, input: OperatorInput) {
    let mut rows = Vec::new();
    board.operator.step(at, input, &mut rows);
    history.operator(rows);
}

#[cfg(feature = "attention")]
fn operate(
    board: &mut Switchboard,
    history: &mut History,
    at: i64,
    kind: &EventKind,
    known: &mut bool,
) {
    let input = match kind {
        EventKind::Focus(focus) => OperatorInput::AgentFocus(focus.clone()),
        EventKind::Window(window) => OperatorInput::Window {
            pid: window.pid,
            project: window.project.clone(),
        },
        EventKind::ReaderAttach { pid, session, .. } => OperatorInput::ReaderAttach {
            pid: *pid,
            session: session.clone(),
        },
        EventKind::ReaderDetach { pid } => OperatorInput::ReaderDetach { pid: *pid },
        EventKind::Input { active } => OperatorInput::Input { active: *active },
        _ => return,
    };
    if !*known && !matches!(input, OperatorInput::Input { .. }) {
        *known = true;
        let directory = board
            .agents()
            .filter(|agent| agent.ended_at.is_none())
            .map(|agent| Known {
                who: Who::Local(agent.key()),
                session: agent.session.clone(),
                project: agent.cwd.clone(),
            })
            .collect();
        feed(board, history, at, OperatorInput::Directory(directory));
    }
    feed(board, history, at, input);
}

#[cfg(feature = "attention")]
fn submit_of(board: &Switchboard, kind: &EventKind) -> Option<Who> {
    let EventKind::Hook(hook) = kind else {
        return None;
    };
    if hook.action != Action::RunStart || !hook.writer.is_empty() {
        return None;
    }
    let key = hook.key.or_else(|| board.holder(&hook.session))?;
    let agent = board.agents().find(|agent| agent.key() == key)?;
    let running = agent.spans.status().is_working();
    (!running).then_some(Who::Local(key))
}

fn is_attention_edge(kind: &EventKind) -> bool {
    #[cfg(feature = "attention")]
    return matches!(
        kind,
        EventKind::Window(_)
            | EventKind::Input { .. }
            | EventKind::ReaderAttach { .. }
            | EventKind::ReaderDetach { .. }
    );
    #[cfg(not(feature = "attention"))]
    {
        let _ = kind;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Harness, Process};

    const START: i64 = 1_800_000_000_000;

    fn process(pid: i32) -> Process {
        Process {
            pid,
            ppid: 1,
            tty: pid,
            harness: Harness::Pi,
            cwd: Some("/tmp/project".into()),
            state: crate::sys::ProcState::Sleeping,
            starttime: 1,
            boot: 1,
            parent: None,
        }
    }

    fn run(board: &mut Switchboard, batch: Vec<Event>, history: &mut History, now: i64) {
        apply(
            board,
            batch,
            &mut report::Heard::new(),
            history,
            &tokio::sync::Notify::new(),
            now,
        );
    }

    fn start_and_end_one(board: &mut Switchboard, history: &mut History) {
        let ended = process(10);
        let key = ended.process_key();
        let batch = vec![
            Event {
                at: START,
                kind: EventKind::ProcessDetect(ended),
            },
            Event {
                at: START + 1,
                kind: EventKind::ProcessDeath(key),
            },
        ];
        run(board, batch, history, START + 1);
    }

    async fn session_after_a_snapshot(
        still_live: fn(Harness, process::ProcessKey) -> bool,
    ) -> Option<String> {
        let agent = Process {
            harness: Harness::Codex,
            ..process(10)
        };
        let key = AgentKey::Process(agent.process_key());
        let (events, inbox) = mpsc::channel(8);
        let (views, mut live) = watch::channel(Default::default());
        let (_queries, query_inbox) = mpsc::channel(1);
        let task = tokio::spawn(run_with(
            Switchboard::new(),
            inbox,
            views,
            query_inbox,
            Default::default(),
            History::Off,
            &[],
            still_live,
        ));
        let snapshot = crate::model::events::Snapshot {
            key,
            session: "s".into(),
            previous: None,
            since: START,
            status: crate::model::status::Status::Idle,
            user_input: false,
        };
        events
            .send(Event {
                at: START,
                kind: EventKind::ProcessDetect(agent),
            })
            .await
            .unwrap();
        live.wait_for(|view: &Arc<LiveView>| !view.targets.is_empty())
            .await
            .unwrap();
        events
            .send(Event {
                at: START + 1,
                kind: EventKind::SessionSnapshot(snapshot),
            })
            .await
            .unwrap();
        drop(events);
        task.await.unwrap().unwrap();
        let view = live.borrow();
        view.targets[0].session.clone()
    }

    #[tokio::test]
    async fn should_keep_or_drop_a_snapshot_when_the_given_liveness_check_decides() {
        assert_eq!(
            session_after_a_snapshot(|_, _| true).await.as_deref(),
            Some("s")
        );
        assert_eq!(session_after_a_snapshot(|_, _| false).await, None);
    }

    #[cfg(feature = "history")]
    fn history_with_dropped_writer() -> History {
        let (sender, receiver) = std::sync::mpsc::channel();
        drop(receiver);
        History::detached(sender)
    }

    #[test]
    fn should_remove_an_ended_agent_after_the_grace_period_when_history_is_off() {
        let mut history = History::Off;
        let mut board = Switchboard::new();
        start_and_end_one(&mut board, &mut history);
        assert_eq!(board.agents().count(), 1);
        run(
            &mut board,
            Vec::new(),
            &mut history,
            START + 1 + ENDED_GRACE_MS + 1,
        );
        assert_eq!(board.agents().count(), 0);
    }

    #[cfg(feature = "history")]
    #[test]
    fn should_remove_an_ended_agent_after_the_grace_period_when_the_history_receiver_is_dropped() {
        let mut history = history_with_dropped_writer();
        let mut board = Switchboard::new();
        start_and_end_one(&mut board, &mut history);
        assert_eq!(board.agents().count(), 1);
        run(
            &mut board,
            Vec::new(),
            &mut history,
            START + 1 + ENDED_GRACE_MS + 1,
        );
        assert_eq!(board.agents().count(), 0);
    }

    #[cfg(feature = "history")]
    #[test]
    fn should_keep_an_ended_agent_during_the_grace_period_when_history_is_working() {
        let (sender, _receiver) = std::sync::mpsc::channel();
        let mut history = History::detached(sender);
        let mut board = Switchboard::new();
        start_and_end_one(&mut board, &mut history);
        run(
            &mut board,
            Vec::new(),
            &mut history,
            START + 1 + ENDED_GRACE_MS - 1,
        );
        assert_eq!(board.agents().count(), 1);
    }

    #[cfg(feature = "history")]
    #[test]
    fn should_keep_live_agents_when_the_history_receiver_is_dropped() {
        let mut history = history_with_dropped_writer();
        let mut board = Switchboard::new();
        let live = Event {
            at: START,
            kind: EventKind::ProcessDetect(process(20)),
        };
        run(&mut board, vec![live], &mut history, START);
        run(
            &mut board,
            Vec::new(),
            &mut history,
            START + 10 * ENDED_GRACE_MS,
        );
        assert_eq!(board.agents().count(), 1);
    }

    #[cfg(feature = "history")]
    #[test]
    fn should_turn_itself_off_and_keep_ingesting_when_the_writer_thread_has_exited() {
        let mut history = history_with_dropped_writer();
        let mut board = Switchboard::new();
        start_and_end_one(&mut board, &mut history);
        assert!(!history.is_on());
        let live = Event {
            at: START + 2,
            kind: EventKind::ProcessDetect(process(30)),
        };
        run(&mut board, vec![live], &mut history, START + 2);
        assert_eq!(board.agents().count(), 2);
    }

    #[cfg(feature = "attention")]
    mod operator {
        use super::*;
        use crate::model::events::{Focus, Hook, WindowContext};
        use crate::model::operator::{Ctx, OperatorRow};

        fn run_start(key: AgentKey, at: i64) -> Event {
            Event {
                at,
                kind: EventKind::Hook(Hook {
                    key: Some(key),
                    session: "s1".into(),
                    writer: String::new(),
                    correlation: None,
                    action: Action::RunStart,
                    user_input: false,
                    label: None,
                    tool: None,
                    hint: false,
                    model: None,
                    provider: None,
                    agent_type: None,
                }),
            }
        }

        fn contexts(board: &Switchboard, now: i64) -> Vec<Ctx> {
            board
                .operator
                .open_tail(now)
                .into_iter()
                .filter_map(|row| match row {
                    OperatorRow::Context { ctx, .. } => Some(ctx),
                    _ => None,
                })
                .collect()
        }

        fn detected(board: &mut Switchboard, history: &mut History) -> AgentKey {
            let agent = process(10);
            let key = AgentKey::Process(agent.process_key());
            let batch = vec![Event {
                at: START,
                kind: EventKind::ProcessDetect(agent),
            }];
            run(board, batch, history, START);
            key
        }

        #[test]
        fn should_follow_focus_and_window_events_when_they_reach_the_operator() {
            let mut board = Switchboard::new();
            let key = detected(&mut board, &mut History::Off);
            let mut known = false;
            operate(
                &mut board,
                &mut History::Off,
                START + 10,
                &EventKind::Focus(Focus::Local(key)),
                &mut known,
            );
            assert_eq!(
                contexts(&board, START + 5_000),
                vec![Ctx::Session(Who::Local(key))]
            );
            operate(
                &mut board,
                &mut History::Off,
                START + 6_000,
                &EventKind::Focus(Focus::None),
                &mut known,
            );
            let window = WindowContext {
                app: "foot".into(),
                pid: 4,
                project: Some("/tmp/project".into()),
            };
            operate(
                &mut board,
                &mut History::Off,
                START + 6_001,
                &EventKind::Window(window),
                &mut known,
            );
            assert_eq!(
                contexts(&board, START + 9_000),
                vec![Ctx::Project("/tmp/project".into())]
            );
        }

        #[test]
        fn should_engage_a_short_visit_when_a_run_starts_from_idle() {
            let mut board = Switchboard::new();
            let mut history = History::Off;
            let key = detected(&mut board, &mut history);
            let mut known = false;
            operate(
                &mut board,
                &mut History::Off,
                START + 10,
                &EventKind::Focus(Focus::Local(key)),
                &mut known,
            );
            run(
                &mut board,
                vec![run_start(key, START + 500)],
                &mut history,
                START + 500,
            );
            assert_eq!(
                contexts(&board, START + 1_000),
                vec![Ctx::Session(Who::Local(key))]
            );
        }

        #[test]
        fn should_not_engage_a_short_visit_when_a_run_starts_while_already_working() {
            let mut board = Switchboard::new();
            let mut history = History::Off;
            let key = detected(&mut board, &mut history);
            run(
                &mut board,
                vec![run_start(key, START + 1)],
                &mut history,
                START + 1,
            );
            let mut known = false;
            operate(
                &mut board,
                &mut History::Off,
                START + 10,
                &EventKind::Focus(Focus::Local(key)),
                &mut known,
            );
            run(
                &mut board,
                vec![run_start(key, START + 500)],
                &mut history,
                START + 500,
            );
            assert!(contexts(&board, START + 1_000).is_empty());
        }

        #[test]
        fn should_read_the_rule_values_from_the_dashboard_settings_when_building_the_operator() {
            let rules = operator_rules();
            let settings = crate::config::dashboard_settings().unwrap();
            assert_eq!(
                rules.switch_engage_ms,
                settings["switch_engage_ms"].as_i64().unwrap()
            );
            assert_eq!(
                rules.away_after_ms,
                settings["away_after_ms"].as_i64().unwrap()
            );
            assert_eq!(rules.utc_offset_ms % 60_000, 0);
        }

        #[test]
        fn should_settle_a_visit_when_the_tick_passes_the_engage_floor() {
            let mut board = Switchboard::new();
            let mut history = History::Off;
            let key = detected(&mut board, &mut history);
            let mut known = false;
            operate(
                &mut board,
                &mut History::Off,
                START + 10,
                &EventKind::Focus(Focus::Local(key)),
                &mut known,
            );
            run(
                &mut board,
                vec![Event {
                    at: START + 3_000,
                    kind: EventKind::Tick,
                }],
                &mut history,
                START + 3_000,
            );
            assert_eq!(
                contexts(&board, START + 3_000),
                vec![Ctx::Session(Who::Local(key))]
            );
        }

        fn hook(key: AgentKey, session: &str, action: Action, at: i64) -> Event {
            let Event {
                kind: EventKind::Hook(hook),
                ..
            } = run_start(key, at)
            else {
                unreachable!()
            };
            Event {
                at,
                kind: EventKind::Hook(Hook {
                    session: session.into(),
                    action,
                    ..hook
                }),
            }
        }

        fn drive(board: &mut Switchboard, history: &mut History, events: Vec<Event>) {
            for event in events {
                if !matches!(event.kind, EventKind::Focus(_)) && !is_attention_edge(&event.kind) {
                    run(board, vec![event], history, START);
                    continue;
                }
                operate(board, history, event.at, &event.kind, &mut false);
                let edge = match event.kind {
                    EventKind::Focus(target) => Edge::Focus(target),
                    EventKind::Window(window) => Edge::Window(window),
                    EventKind::Input { active } => Edge::Input(active),
                    EventKind::ReaderAttach {
                        pid,
                        starttime,
                        window,
                        resource,
                        title,
                        agent,
                        session,
                    } => Edge::ReaderAttach {
                        pid,
                        starttime,
                        window,
                        resource,
                        title,
                        agent,
                        session,
                    },
                    EventKind::ReaderDetach { pid } => Edge::ReaderDetach { pid },
                    _ => continue,
                };
                history.edge(event.at, edge);
            }
        }

        fn order(row: &OperatorRow) -> (u8, i64, i64) {
            match row {
                OperatorRow::Context { start, end, .. } => (0, *start, *end),
                OperatorRow::Switch { at, .. } => (1, *at, 0),
                OperatorRow::Recovery { start, end } => (2, *start, *end),
                OperatorRow::Away { start, end } => (3, *start, *end),
            }
        }

        #[test]
        fn should_give_the_same_rows_when_edges_are_replayed_as_when_ingested_live() {
            // Fixture avoids open-run submits, same-ms edges, 1 ms focus stamping and agents whose session or cwd changed.
            let (sender, receiver) = std::sync::mpsc::channel();
            let mut history = History::detached(sender);
            let mut board = Switchboard::new();
            let (a, b) = (process(10), process(20));
            let (ka, kb) = (
                AgentKey::Process(a.process_key()),
                AgentKey::Process(b.process_key()),
            );
            let at = |ms: i64| START + ms;
            let events = vec![
                Event {
                    at: at(0),
                    kind: EventKind::ProcessDetect(a),
                },
                Event {
                    at: at(0),
                    kind: EventKind::ProcessDetect(b),
                },
                hook(ka, "sa", Action::RunStart, at(100)),
                hook(ka, "sa", Action::RunEnd, at(400)),
                Event {
                    at: at(1_000),
                    kind: EventKind::Focus(Focus::Local(ka)),
                },
                Event {
                    at: at(1_500),
                    kind: EventKind::Input { active: true },
                },
                Event {
                    at: at(3_000),
                    kind: EventKind::Focus(Focus::Local(kb)),
                },
                Event {
                    at: at(3_100),
                    kind: EventKind::Input { active: true },
                },
                hook(kb, "sb", Action::RunStart, at(4_000)),
                hook(kb, "sb", Action::RunEnd, at(4_500)),
                Event {
                    at: at(6_000),
                    kind: EventKind::Focus(Focus::None),
                },
                Event {
                    at: at(6_001),
                    kind: EventKind::Window(WindowContext {
                        app: "foot".into(),
                        pid: 77,
                        project: Some("/p".into()),
                    }),
                },
                Event {
                    at: at(6_002),
                    kind: EventKind::ReaderAttach {
                        pid: 77,
                        starttime: 1,
                        window: 2,
                        resource: "/r/sa.md".into(),
                        title: "Plan".into(),
                        agent: Some("pi".into()),
                        session: Some("sa".into()),
                    },
                },
                Event {
                    at: at(20_000),
                    kind: EventKind::Input { active: false },
                },
                Event {
                    at: at(200_000),
                    kind: EventKind::Input { active: true },
                },
                Event {
                    at: at(300_000),
                    kind: EventKind::Tick,
                },
            ];
            drive(&mut board, &mut history, events);
            let mut conn = crate::history::open(std::path::Path::new(":memory:")).unwrap();
            let mut live = Vec::new();
            for message in receiver.try_iter() {
                if let crate::history::Message::Settled(mut settled) = message {
                    live.extend(std::mem::take(&mut settled.operator));
                    crate::history::write_settled(&mut conn, &settled).unwrap();
                }
            }
            let reader: (i64, String, String) = conn
                .query_row(
                    "SELECT \"window\", resource, title FROM reader_edges",
                    [],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .unwrap();
            assert_eq!(reader, (2, "/r/sa.md".into(), "Plan".into()));
            let count =
                |wanted: fn(&OperatorRow) -> bool| live.iter().filter(|row| wanted(row)).count();
            assert_eq!(
                count(|row| matches!(row, OperatorRow::Switch { .. })),
                2,
                "{live:?}"
            );
            assert_eq!(
                count(|row| matches!(row, OperatorRow::Recovery { .. })),
                2,
                "{live:?}"
            );
            assert_eq!(
                count(|row| matches!(row, OperatorRow::Away { .. })),
                1,
                "{live:?}"
            );
            assert_eq!(
                count(|row| matches!(row, OperatorRow::Context { .. })),
                2,
                "{live:?}"
            );
            let day = START - START % 86_400_000;
            let rules = crate::model::operator::OperatorRules::default();
            crate::history::operator::rebuild(&mut conn, day, at(400_000), rules).unwrap();
            let mut replayed =
                crate::history::operator::read(&conn, day, day + 86_400_000).unwrap();
            replayed.sort_by_key(order);
            live.sort_by_key(order);
            assert_eq!(replayed, live);
        }
    }
}
