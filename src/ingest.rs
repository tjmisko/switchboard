use crate::{events::{Event, EventKind}, live::LiveView, log::Log, process, switchboard::Switchboard};
use std::{io, sync::Arc};
use tokio::sync::{mpsc, watch};

pub async fn run(mut log: Log, mut board: Switchboard, mut rx: mpsc::Receiver<Event>, views: watch::Sender<Arc<LiveView>>) -> io::Result<()> {
    let mut reconciliation = Vec::new();
    for agent in board.agents().filter(|a| a.ended_at.is_none()) {
        let key = agent.process.process_key();
        if key.boot != process::boot_id() || process::definitely_dead(key) {
            reconciliation.push(Event::now(EventKind::ProcessDeath(key)));
        }
    }
    log.append(&reconciliation)?;
    for event in reconciliation { board.apply(event); }
    let mut version = 1;
    views.send_replace(Arc::new(LiveView::new(&board, version, chrono::Utc::now().timestamp_millis())));
    while let Some(first) = rx.recv().await {
        let mut events = vec![first];
        for _ in 1..64 {
            let Ok(event) = rx.try_recv() else { break; };
            events.push(event);
        }
        let result = tokio::task::spawn_blocking(move || {
            let result = log.append(&events);
            (log, events, result)
        }).await.map_err(io::Error::other)?;
        log = result.0;
        result.2?;
        let mut dirty = false;
        let mut at = 0;
        for event in result.1 { at = at.max(event.at); dirty |= board.apply(event); }
        if dirty {
            version += 1;
            views.send_replace(Arc::new(LiveView::new(&board, version, at)));
        }
        tokio::task::yield_now().await;
    }
    Ok(())
}
