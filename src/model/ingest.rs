use crate::{
    model::agents::AgentKey,
    model::events::{Event, EventKind},
    history::{Edge, History},
    model::live::LiveView,
    process, provider,
    model::switchboard::Switchboard,
};
use std::{io, sync::Arc};
use tokio::sync::{mpsc, oneshot, watch};

const ENDED_GRACE_MS: i64 = 60_000;

pub struct Query {
    pub window: crate::view::Window,
    pub reply: oneshot::Sender<crate::view::History>,
}

pub async fn run(
    mut board: Switchboard,
    mut rx: mpsc::Receiver<Event>,
    views: watch::Sender<Arc<LiveView>>,
    mut queries: mpsc::Receiver<Query>,
    rescan: Arc<tokio::sync::Notify>,
    mut history: History,
    customs: &'static [crate::harness::Custom],
) -> io::Result<()> {
    let mut reconciliation = Vec::new();
    let mut heard = provider::Heard::new();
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
                    .filter(|(_, harness, key)| harness.still_live(*key))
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
            let (reports, mut batch): (Vec<_>, Vec<_>) = batch
                .into_iter()
                .partition(|event| {
                    matches!(
                        event.kind,
                        EventKind::Usage(_)
                            | EventKind::ToolCallObserved(_)
                            | EventKind::Activity { .. }
                            | EventKind::Focus(_)
                    ) || is_attention_edge(&event.kind)
                });
            for event in reports {
                match event.kind {
                    EventKind::Usage(usage) => {
                        batch.push(Event { at: event.at, kind: EventKind::Usage(usage.clone()) });
                        history.usage(event.at, usage);
                    }
                    EventKind::ToolCallObserved(call) => history.tool_call(call),
                    EventKind::Activity { active } => history.edge(event.at, Edge::Activity(active)),
                    EventKind::Focus(target) => history.edge(event.at, Edge::Focus(target)),
                    #[cfg(feature = "attention")]
                    EventKind::Window(window) => history.edge(event.at, Edge::Window(window)),
                    #[cfg(feature = "attention")]
                    EventKind::Input { active } => history.edge(event.at, Edge::Input(active)),
                    #[cfg(feature = "attention")]
                    EventKind::ReaderAttach { pid, starttime, agent, session } => {
                        history.edge(event.at, Edge::ReaderAttach { pid, starttime, agent, session })
                    }
                    #[cfg(feature = "attention")]
                    EventKind::ReaderDetach { pid } => history.edge(event.at, Edge::ReaderDetach { pid }),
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
    heard: &mut provider::Heard,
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
                for expanded in provider::expand(board, heard, provided, event.at) {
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
        dirty |= history.apply(board, event);
        if tick {
            for ended in provider::stale(board, heard, tick_at) {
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

fn is_attention_edge(kind: &EventKind) -> bool {
    #[cfg(feature = "attention")]
    return matches!(
        kind,
        EventKind::Window(_) | EventKind::Input { .. } | EventKind::ReaderAttach { .. } | EventKind::ReaderDetach { .. }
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
            &mut provider::Heard::new(),
            history,
            &tokio::sync::Notify::new(),
            now,
        );
    }

    fn start_and_end_one(board: &mut Switchboard, history: &mut History) {
        let ended = process(10);
        let key = ended.process_key();
        let batch = vec![
            Event { at: START, kind: EventKind::ProcessDetect(ended) },
            Event { at: START + 1, kind: EventKind::ProcessDeath(key) },
        ];
        run(board, batch, history, START + 1);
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
        run(&mut board, Vec::new(), &mut history, START + 1 + ENDED_GRACE_MS + 1);
        assert_eq!(board.agents().count(), 0);
    }

    #[cfg(feature = "history")]
    #[test]
    fn should_remove_an_ended_agent_after_the_grace_period_when_the_history_receiver_is_dropped() {
        let mut history = history_with_dropped_writer();
        let mut board = Switchboard::new();
        start_and_end_one(&mut board, &mut history);
        assert_eq!(board.agents().count(), 1);
        run(&mut board, Vec::new(), &mut history, START + 1 + ENDED_GRACE_MS + 1);
        assert_eq!(board.agents().count(), 0);
    }

    #[cfg(feature = "history")]
    #[test]
    fn should_keep_an_ended_agent_during_the_grace_period_when_history_is_working() {
        let (sender, _receiver) = std::sync::mpsc::channel();
        let mut history = History::detached(sender);
        let mut board = Switchboard::new();
        start_and_end_one(&mut board, &mut history);
        run(&mut board, Vec::new(), &mut history, START + 1 + ENDED_GRACE_MS - 1);
        assert_eq!(board.agents().count(), 1);
    }

    #[cfg(feature = "history")]
    #[test]
    fn should_keep_live_agents_when_the_history_receiver_is_dropped() {
        let mut history = history_with_dropped_writer();
        let mut board = Switchboard::new();
        let live = Event { at: START, kind: EventKind::ProcessDetect(process(20)) };
        run(&mut board, vec![live], &mut history, START);
        run(&mut board, Vec::new(), &mut history, START + 10 * ENDED_GRACE_MS);
        assert_eq!(board.agents().count(), 1);
    }

    #[cfg(feature = "history")]
    #[test]
    fn should_turn_itself_off_and_keep_ingesting_when_the_writer_thread_has_exited() {
        let mut history = history_with_dropped_writer();
        let mut board = Switchboard::new();
        start_and_end_one(&mut board, &mut history);
        assert!(!history.is_on());
        let live = Event { at: START + 2, kind: EventKind::ProcessDetect(process(30)) };
        run(&mut board, vec![live], &mut history, START + 2);
        assert_eq!(board.agents().count(), 2);
    }
}
