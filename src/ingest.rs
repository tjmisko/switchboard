use crate::{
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
    let mut persisted = true;
    let mut reconciliation = Vec::new();
    let mut heard = provider::Heard::new();
    let started = chrono::Utc::now().timestamp_millis();
    for agent in board.agents().filter(|a| a.ended_at.is_none()) {
        let key = agent.process.process_key();
        if key.provided() {
            heard.insert(key, started);
            continue;
        }
        if key.boot != process::boot_id() || process::definitely_dead(key) {
            reconciliation.push(Event::now(EventKind::ProcessDeath(key)));
        }
    }
    apply(
        &mut board,
        reconciliation,
        &mut heard,
        &history,
        &rescan,
        &mut persisted,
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
                EventKind::CodexState(s) => Some(s.key),
                _ => None,
            })
            .collect();
        if !recovered.is_empty() {
            let valid: std::collections::HashSet<_> = tokio::task::spawn_blocking(move || {
                recovered
                    .into_iter()
                    .filter(|key| crate::codex::recovery::live(*key))
                    .collect()
            })
            .await
            .map_err(io::Error::other)?;
            events.retain(
                |event| !matches!(&event.kind, EventKind::CodexState(s) if !valid.contains(&s.key)),
            );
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
                    .filter_map(|key| process::snapshot(key, customs).map(|p| (key, p)))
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
                &mut persisted,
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
    persisted: &mut bool,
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
                a.process.process_key() == key && a.process.harness == crate::Harness::Claude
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
        *persisted &= history.send(Record::Journal(entries)).is_ok();
    }
    let closed = board.take_closed();
    if !closed.is_empty() {
        *persisted &= history.send(Record::Closed(closed)).is_ok();
    }
    let settled = board.take_settled();
    if !settled.is_empty() {
        *persisted &= history.send(Record::Settled(settled)).is_ok();
    }
    // Ended agents stay a minute so the writer can flush their rows before they leave memory.
    if *persisted {
        board.prune(chrono::Utc::now().timestamp_millis() - ENDED_GRACE_MS);
    }
    board.trim_flushed(flushed.activity_at(), flushed.focus_at());
    (dirty, at)
}
