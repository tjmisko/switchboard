//! Reads Claude's idle marker from pane title.

use crate::{
    harness::Harness,
    model::events::{Action, Event, EventKind, Hook},
    model::live::LiveView,
    model::location::Location,
    model::status::Status,
    nav::PaneSample,
};
use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::{mpsc, watch};

pub fn idle_hint(title: &str) -> bool {
    title.trim().starts_with('✳')
}

const HINT_AFTER: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct IdleHints {
    idle_since: HashMap<Location, Instant>,
    sent: HashMap<Location, i64>,
}

impl IdleHints {
    pub fn observe(
        &mut self,
        tty: Location,
        idle: bool,
        status: Status,
        status_since: i64,
        now: Instant,
        now_ms: i64,
    ) -> bool {
        if !idle {
            self.idle_since.remove(&tty);
            return false;
        }
        let since = *self.idle_since.entry(tty).or_insert(now);
        if status != Status::Working || now.duration_since(since) < HINT_AFTER {
            return false;
        }
        if now_ms.saturating_sub(status_since) < HINT_AFTER.as_millis() as i64 {
            return false;
        }
        if self.sent.get(&tty) == Some(&status_since) {
            return false;
        }
        self.sent.insert(tty, status_since);
        true
    }

    pub fn unsend(&mut self, tty: Location) {
        self.sent.remove(&tty);
    }

    pub fn retain(&mut self, live: impl Fn(Location) -> bool) {
        self.idle_since.retain(|tty, _| live(*tty));
        self.sent.retain(|tty, _| live(*tty));
    }
}

pub fn hint_events(
    hints: &mut IdleHints,
    view: &LiveView,
    sample: &PaneSample,
    now: Instant,
    now_ms: i64,
) -> Vec<(Location, Event)> {
    if !sample.ok {
        return Vec::new();
    }
    hints.retain(|tty| sample.titles.contains_key(&tty));
    let mut found = Vec::new();
    for target in &view.targets {
        let Some(location) = target.location else {
            continue;
        };
        let Some(pane) = sample.titles.get(&location) else {
            continue;
        };
        if target.harness != Harness::Claude || target.suspended {
            continue;
        }
        let idle = idle_hint(&pane.title);
        if !hints.observe(
            location,
            idle,
            target.status,
            target.status_since,
            now,
            now_ms,
        ) {
            continue;
        }
        let Some(session) = target.session.clone() else {
            hints.unsend(location);
            continue;
        };
        let event = Event {
            at: now_ms,
            kind: EventKind::Hook(Hook {
                key: Some(target.key),
                session,
                writer: String::new(),
                correlation: None,
                action: Action::RunEnd,
                user_input: false,
                label: None,
                tool: None,
                hint: true,
                model: None,
                provider: None,
                agent_type: None,
            }),
        };
        found.push((location, event));
    }
    found
}

pub async fn run(
    views: watch::Receiver<Arc<LiveView>>,
    mut samples: watch::Receiver<Arc<PaneSample>>,
    events: mpsc::WeakSender<Event>,
) {
    let mut hints = IdleHints::default();
    while samples.changed().await.is_ok() {
        let sample = samples.borrow_and_update().clone();
        let view = views.borrow().clone();
        let now = Instant::now();
        let now_ms = chrono::Utc::now().timestamp_millis();
        for (location, event) in hint_events(&mut hints, &view, &sample, now, now_ms) {
            let Some(events) = events.upgrade() else {
                return;
            };
            if events.try_send(event).is_err() {
                hints.unsend(location);
            }
        }
    }
}
