//! Receives event datagrams on hooks socket.

use crate::{
    model::events::{Event, EventKind},
    wire,
};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::{net::UnixDatagram, sync::mpsc};

pub static RECEIVED: AtomicU64 = AtomicU64::new(0);
pub static MALFORMED: AtomicU64 = AtomicU64::new(0);
pub static DROPPED: AtomicU64 = AtomicU64::new(0);

pub async fn run(
    socket: UnixDatagram,
    tx: mpsc::Sender<Event>,
    hints: mpsc::Sender<crate::process::ProcessKey>,
) -> std::io::Result<()> {
    let mut bytes = vec![0; wire::MAX_RECORD + 1];
    loop {
        let n = socket.recv(&mut bytes).await?;
        RECEIVED.fetch_add(1, Ordering::Relaxed);
        let Ok(event) = wire::decode(&bytes[..n]) else {
            MALFORMED.fetch_add(1, Ordering::Relaxed);
            continue;
        };
        if !matches!(
            event.kind,
            EventKind::Hook(_)
                | EventKind::Usage(_)
                | EventKind::Activity { .. }
                | EventKind::ChildObserved(_)
                | EventKind::ToolWaitObserved(_)
                | EventKind::ToolCallObserved(_)
                | EventKind::WorkflowObserved { .. }
                | EventKind::WorkerObserved { .. }
                | EventKind::TaskStarted(_)
                | EventKind::TaskEnded { .. }
                | EventKind::TaskSnapshot { .. }
        ) {
            MALFORMED.fetch_add(1, Ordering::Relaxed);
            continue;
        }
        if matches!(
            event.kind,
            EventKind::Usage(_)
                | EventKind::ChildObserved(_)
                | EventKind::ToolWaitObserved(_)
                | EventKind::ToolCallObserved(_)
                | EventKind::WorkflowObserved { .. }
                | EventKind::WorkerObserved { .. }
                | EventKind::TaskStarted(_)
                | EventKind::TaskEnded { .. }
                | EventKind::TaskSnapshot { .. }
        ) {
            if tx.send(event).await.is_err() {
                return Ok(());
            }
            continue;
        }
        if let EventKind::Hook(hook) = &event.kind
            && let Some(crate::model::agents::AgentKey::Process(key)) = hook.key
        {
            let _ = hints.try_send(key);
        }
        if tx.try_send(event).is_err() {
            DROPPED.fetch_add(1, Ordering::Relaxed);
        }
    }
}
