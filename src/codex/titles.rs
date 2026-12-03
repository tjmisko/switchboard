//! Reads a Codex session's blocked state from its pane title.

use crate::{
    model::events::{BlockSighting, Event, EventKind},
    harness::Harness,
    model::live::Target,
    nav::PaneSample,
};
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

pub fn title_events(targets: &[Target], sample: &PaneSample) -> Vec<Event> {
    let mut found = Vec::new();
    for target in targets.iter().filter(|t| t.harness == Harness::Codex) {
        let Some(session) = &target.session else {
            continue;
        };
        let pane = target
            .location
            .and_then(|location| sample.titles.get(&location));
        let (pane, blocked) = pane.map_or((String::new(), None), |pane| {
            (pane.pane.clone(), super::title_blocked(&pane.title))
        });
        found.push(Event {
            at: sample.sampled_at,
            kind: EventKind::BlockSighting(BlockSighting {
                key: target.key,
                session: session.clone(),
                pane,
                blocked,
            }),
        });
    }
    found
}

pub async fn run(
    views: watch::Receiver<Arc<crate::model::live::LiveView>>,
    mut samples: watch::Receiver<Arc<PaneSample>>,
    events: mpsc::WeakSender<Event>,
) {
    while samples.changed().await.is_ok() {
        let sample = samples.borrow_and_update().clone();
        let targets = views.borrow().targets.clone();
        for event in title_events(&targets, &sample) {
            let Some(events) = events.upgrade() else {
                return;
            };
            if events.send(event).await.is_err() {
                return;
            }
        }
    }
}
