use crate::{
    events::{Event, EventKind},
    live::LiveView,
    log::Log,
    process,
    switchboard::Switchboard,
};
use std::{io, sync::Arc};
use tokio::sync::{mpsc, oneshot, watch};

pub struct Query {
    pub window: crate::view::Window,
    pub reply: oneshot::Sender<crate::view::History>,
}

pub async fn run(
    mut log: Log,
    mut board: Switchboard,
    mut rx: mpsc::Receiver<Event>,
    views: watch::Sender<Arc<LiveView>>,
    mut queries: mpsc::Receiver<Query>,
    rescan: Arc<tokio::sync::Notify>,
    history: std::sync::mpsc::Sender<crate::history::Record>,
) -> io::Result<()> {
    let mut reconciliation = Vec::new();
    for agent in board.agents().filter(|a| a.ended_at.is_none()) {
        let key = agent.process.process_key();
        if key.boot != process::boot_id() || process::definitely_dead(key) {
            reconciliation.push(Event::now(EventKind::ProcessDeath(key)));
        }
    }
    if !reconciliation.is_empty() {
        log.append(&reconciliation)?;
    }
    for event in reconciliation {
        board.apply(event);
    }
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
                let _ = query.reply.send(crate::view::History { version, generated_at, agents, usage: Vec::new(), activity: board.activity().to_vec() });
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
        let unknown: std::collections::HashSet<_> = events
            .iter()
            .filter_map(|event| match &event.kind {
                EventKind::Hook(h) => h.key.filter(|key| !board.contains(*key)),
                _ => None,
            })
            .collect();
        if !unknown.is_empty() {
            let found = tokio::task::spawn_blocking(move || {
                unknown
                    .into_iter()
                    .filter_map(|key| process::snapshot(key).map(|p| (key, p)))
                    .collect::<std::collections::HashMap<_, _>>()
            })
            .await
            .map_err(io::Error::other)?;
            let mut found = found;
            let mut expanded = Vec::new();
            for event in events {
                if let EventKind::Hook(h) = &event.kind
                    && let Some(key) = h.key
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
                    let _ = history.send(crate::history::Record::Usage { at: event.at, usage });
                }
            }
            if batch.is_empty() {
                tokio::task::yield_now().await;
                continue;
            }
            let result = tokio::task::spawn_blocking(move || {
                let result = log.append(&batch);
                (log, batch, result)
            })
            .await
            .map_err(io::Error::other)?;
            log = result.0;
            result.2?;
            let mut dirty = false;
            let mut live_dirty = false;
            let mut at = 0;
            for event in result.1 {
                at = at.max(event.at);
                if matches!(&event.kind, EventKind::Hook(h) if h.action == crate::events::Action::Rescan)
                    || matches!(&event.kind, EventKind::Hook(h) if h.action == crate::events::Action::RunEnd
                    && h.writer.is_empty()
                    && h.key.is_some_and(|key| board.agents().any(|a| {
                        a.process.process_key() == key && a.process.harness == crate::Harness::Claude
                    })))
                {
                    rescan.notify_one();
                }
                let changed = board.apply(event);
                dirty |= changed;
                live_dirty |= changed;
            }
            let closed = board.take_closed();
            if !closed.is_empty() {
                let _ = history.send(crate::history::Record::Closed(closed));
            }
            let settled = board.take_settled();
            if !settled.is_empty() {
                let _ = history.send(crate::history::Record::Settled(settled));
            }
            if dirty {
                version += 1;
                generated_at = at;
                if live_dirty {
                    let next = Arc::new(LiveView::new(&board, version, at));
                    let changed = {
                        let old = views.borrow();
                        old.targets != next.targets || old.omitted != next.omitted
                    };
                    if changed {
                        views.send_replace(next);
                    }
                }
            }
            tokio::task::yield_now().await;
        }
        tokio::task::yield_now().await;
    }
}
