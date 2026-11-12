use crate::{
    agents::AgentKey,
    events::{Event, EventKind},
    history::{Flushed, Record},
    journal,
    live::LiveView,
    process, provider,
    switchboard::Switchboard,
};
use std::{io, sync::Arc};
use tokio::sync::{mpsc, oneshot, watch};

const ENDED_GRACE_MS: i64 = 60_000;

pub struct Query {
    pub window: crate::view::Window,
    pub reply: oneshot::Sender<crate::view::History>,
}

#[allow(clippy::too_many_arguments)]
pub async fn run(
    mut board: Switchboard,
    mut rx: mpsc::Receiver<Event>,
    views: watch::Sender<Arc<LiveView>>,
    mut queries: mpsc::Receiver<Query>,
    rescan: Arc<tokio::sync::Notify>,
    history: std::sync::mpsc::Sender<Record>,
    flushed: Flushed,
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
        &history,
        &rescan,
        chrono::Utc::now().timestamp_millis(),
        &flushed,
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
            event = rx.recv() => match event { Some(event) => event, None => return Ok(()) },
            Some(query) = queries.recv() => {
                let agents = board.agents().filter(|a| a.observed_at < query.window.end && a.ended_at.is_none_or(|end| end > query.window.start)).cloned().collect();
                let _ = query.reply.send(crate::view::History { version, generated_at, agents, usage: Vec::new(), activity: board.activity_around(query.window.start, query.window.end), focus: board.focus_around(query.window.start, query.window.end) });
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
                    .filter(|(_, harness, key)| harness.rules().takes_snapshots && harness.still_live(*key))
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
            let (reports, batch): (Vec<_>, Vec<_>) = batch
                .into_iter()
                .partition(|event| matches!(event.kind, EventKind::Usage(_)));
            for event in reports {
                if let EventKind::Usage(usage) = event.kind {
                    let _ = history.send(Record::Usage {
                        at: event.at,
                        usage,
                    });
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
                &history,
                &rescan,
                chrono::Utc::now().timestamp_millis(),
                &flushed,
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
    history: &std::sync::mpsc::Sender<Record>,
    rescan: &tokio::sync::Notify,
    now: i64,
    flushed: &Flushed,
) -> (bool, i64) {
    let mut dirty = false;
    let mut at = 0;
    let mut entries = Vec::new();
    for event in batch {
        at = at.max(event.at);
        let event = match event.kind {
            EventKind::Provided(provided) => {
                for expanded in provider::expand(board, heard, provided, event.at) {
                    dirty |= journal::apply(board, expanded, &mut entries);
                }
                continue;
            }
            kind => Event { at: event.at, kind },
        };
        let tick = matches!(event.kind, EventKind::Tick);
        let tick_at = event.at;
        if matches!(&event.kind, EventKind::Hook(h) if h.action == crate::events::Action::Rescan)
            || matches!(&event.kind, EventKind::Hook(h) if h.action == crate::events::Action::RunEnd
            && h.writer.is_empty()
            && h.key.is_some_and(|key| board.agents().any(|a| {
                a.key() == key && a.harness.rules().rescans_on_run_end
            })))
        {
            rescan.notify_one();
        }
        dirty |= journal::apply(board, event, &mut entries);
        if tick {
            for ended in provider::stale(board, heard, tick_at) {
                dirty |= journal::apply(board, ended, &mut entries);
            }
        }
    }
    if !entries.is_empty() {
        let _ = history.send(Record::Journal(entries));
    }
    let closed = board.take_closed();
    if !closed.is_empty() {
        let _ = history.send(Record::Closed(closed));
    }
    let settled = board.take_settled();
    if !settled.is_empty() {
        let _ = history.send(Record::Settled(settled));
    }
    // Ended agents stay a minute so the writer can flush their rows before they leave memory.
    board.prune(now - ENDED_GRACE_MS);
    board.trim_flushed(flushed.activity_at(), flushed.focus_at());
    (dirty, at)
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
        }
    }

    fn run(
        board: &mut Switchboard,
        batch: Vec<Event>,
        history: &std::sync::mpsc::Sender<Record>,
        now: i64,
    ) {
        apply(
            board,
            batch,
            &mut provider::Heard::new(),
            history,
            &tokio::sync::Notify::new(),
            now,
            &Flushed::default(),
        );
    }

    fn start_and_end_one(board: &mut Switchboard, history: &std::sync::mpsc::Sender<Record>) {
        let ended = process(10);
        let key = ended.process_key();
        let batch = vec![
            Event { at: START, kind: EventKind::ProcessDetect(ended) },
            Event { at: START + 1, kind: EventKind::ProcessDeath(key) },
        ];
        run(board, batch, history, START + 1);
    }

    #[test]
    fn should_remove_an_ended_agent_after_the_grace_period_when_the_history_receiver_is_dropped() {
        let (history, receiver) = std::sync::mpsc::channel();
        drop(receiver);
        let mut board = Switchboard::new();
        start_and_end_one(&mut board, &history);
        assert_eq!(board.agents().count(), 1);
        run(&mut board, Vec::new(), &history, START + 1 + ENDED_GRACE_MS + 1);
        assert_eq!(board.agents().count(), 0);
    }

    #[test]
    fn should_keep_an_ended_agent_during_the_grace_period_when_history_is_working() {
        let (history, _receiver) = std::sync::mpsc::channel();
        let mut board = Switchboard::new();
        start_and_end_one(&mut board, &history);
        run(&mut board, Vec::new(), &history, START + 1 + ENDED_GRACE_MS - 1);
        assert_eq!(board.agents().count(), 1);
    }

    #[test]
    fn should_keep_live_agents_when_the_history_receiver_is_dropped() {
        let (history, receiver) = std::sync::mpsc::channel();
        drop(receiver);
        let mut board = Switchboard::new();
        let live = Event { at: START, kind: EventKind::ProcessDetect(process(20)) };
        run(&mut board, vec![live], &history, START);
        run(&mut board, Vec::new(), &history, START + 10 * ENDED_GRACE_MS);
        assert_eq!(board.agents().count(), 1);
    }
}
