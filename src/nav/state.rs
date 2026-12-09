//! Navigation State: selected, focused, order, and metrics.

use super::{
    CHECK_SLACK, Confirmations, Map, PaneFocus, PaneState, Pending, VERIFY_FOR, Work, choose,
    choose_any,
    commands::{Command, Verb},
    dispatch,
    focus::{Confirm, FocusStrategy, NO_DESKTOP},
    multi_window, pane_tty, remote_bound, ring_status, route_for_address, route_for_command,
    verify,
};
use crate::{
    federation::{self, RemoteKey, RowId},
    model::agents::AgentKey,
    model::live::LiveView,
    model::location::Location,
    model::status::Status,
    reattach::Unbound,
    remote::{Link, Msg},
    route::Route,
    wm::Wm,
};
use std::{
    io,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{mpsc, oneshot, watch};

pub struct Done {
    reply: oneshot::Sender<String>,
    result: io::Result<u128>,
    address: Option<String>,
    route: Option<Route>,
    pid: i64,
    local: Option<AgentKey>,
    remote: Option<RemoteKey>,
    received: Instant,
    desktop: (Wm, FocusStrategy),
}

struct Planned {
    work: Work,
    address: Option<String>,
    route: Option<Route>,
    pid: i64,
    local: Option<AgentKey>,
    remote: Option<RemoteKey>,
}

pub struct Nav {
    map: Arc<Map>,
    selected: Option<AgentKey>,
    selected_remote: Option<RemoteKey>,
    observed_remote: Option<RemoteKey>,
    confirmations: Confirmations,
    max_queue: usize,
    in_flight: usize,
    stale_route: u64,
    attention_only: bool,
    last_completed: Instant,
    verifying: Option<tokio::task::AbortHandle>,
    last_gate: Option<oneshot::Receiver<()>>,
    focused: watch::Sender<Option<AgentKey>>,
    maps: watch::Sender<Arc<Map>>,
    desktop: watch::Receiver<Option<Wm>>,
    link: Link,
    done: mpsc::UnboundedSender<Done>,
    verified: mpsc::UnboundedSender<(Instant, bool)>,
    pane_focus: PaneFocus,
}

impl Nav {
    pub fn new(
        focused: watch::Sender<Option<AgentKey>>,
        maps: watch::Sender<Arc<Map>>,
        desktop: watch::Receiver<Option<Wm>>,
        link: Link,
        channels: (
            mpsc::UnboundedSender<Done>,
            mpsc::UnboundedSender<(Instant, bool)>,
        ),
    ) -> Nav {
        let map = maps.borrow().clone();
        Nav {
            map,
            selected: None,
            selected_remote: None,
            observed_remote: None,
            confirmations: Confirmations::default(),
            max_queue: 0,
            in_flight: 0,
            stale_route: 0,
            attention_only: false,
            last_completed: Instant::now(),
            verifying: None,
            last_gate: None,
            focused,
            maps,
            desktop,
            link,
            done: channels.0,
            verified: channels.1,
            pane_focus: PaneFocus::default(),
        }
    }

    pub fn selected(&self) -> Option<AgentKey> {
        self.selected
    }

    pub fn in_flight(&self) -> usize {
        self.in_flight
    }

    pub fn focus_target(&self) -> crate::model::events::Focus {
        match *self.focused.borrow() {
            Some(key) => crate::model::events::Focus::Local(key),
            None => self.observed_remote.clone().map_or(
                crate::model::events::Focus::None,
                crate::model::events::Focus::Remote,
            ),
        }
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.confirmations.deadline()
    }

    pub fn on_deadline(&mut self) {
        if let Some(p) = self.confirmations.expire(Instant::now()) {
            eprintln!("focus not confirmed for pid {} window {}", p.pid, p.address);
        }
    }

    fn set_focused(&self, next: Option<AgentKey>) {
        self.focused.send_if_modified(|old| {
            let changed = *old != next;
            *old = next;
            changed
        });
    }

    fn key_at(view: &LiveView, tty: Option<Location>) -> Option<AgentKey> {
        let tty = tty?;
        view.targets
            .iter()
            .find(|t| t.location == Some(tty))
            .map(|t| t.key)
    }

    fn remote_at(&self, tty: Option<Location>) -> Option<RemoteKey> {
        let (gui, window, pane) = self.map.routes.get(&tty?)?.wezterm_ids()?;
        remote_bound(&self.link, (gui?, window, pane))
    }

    pub fn on_map(&mut self, map: Arc<Map>, view: &LiveView) {
        self.map = map;
        if self.in_flight != 0 || self.map.sampled <= self.last_completed {
            return;
        }
        self.selected = Self::key_at(view, self.map.focused);
        self.set_focused(self.selected);
        let remote = match self.selected {
            Some(_) => None,
            None => self.remote_at(self.map.focused),
        };
        self.observed_remote = remote.clone();
        self.selected_remote = remote;
    }

    pub fn on_active_window(&mut self, map: Arc<Map>, address: Option<String>, view: &LiveView) {
        self.map = map;
        // An app-granular desktop confirms at pane level instead (`verify`).
        let by_event = (*self.desktop.borrow()).map(|wm| wm.focus_strategy().confirm())
            == Some(Confirm::ActiveWindowEvent);
        if let Some(address) = address.as_ref().filter(|_| by_event) {
            self.confirmations.confirm(address, Instant::now());
        }
        let current = self.selected.and_then(|k| {
            view.targets
                .iter()
                .find(|t| t.key == k)
                .and_then(|t| t.location)
        });
        let tty = route_for_address(&self.map.routes, address.as_deref(), current);
        let mut next = (*self.map).clone();
        next.focused = tty;
        self.map = Arc::new(next);
        self.maps.send_replace(self.map.clone());
        let observed = Self::key_at(view, tty);
        self.last_completed = Instant::now();
        self.set_focused(observed);
        self.observed_remote = match observed {
            Some(_) => None,
            None => self.remote_at(tty),
        };
        if self.in_flight > 0 {
            return;
        }
        self.selected = observed;
        self.selected_remote = self.observed_remote.clone();
    }

    pub fn on_verified(&mut self, received: Instant, landed: bool) {
        if landed {
            self.confirmations
                .confirm_verified(received, Instant::now());
        } else if let Some(p) = self.confirmations.fail_verified(received) {
            eprintln!("focus did not land for pid {} window {}", p.pid, p.address);
        }
    }

    pub fn on_command(
        &mut self,
        command: Command,
        reply: oneshot::Sender<String>,
        received: Instant,
        view: &LiveView,
    ) {
        match command {
            Command::Metrics => {
                let _ = reply.send(self.metrics());
            }
            Command::Health => {
                let _ = reply.send(format!("{}\n", crate::setup::health_json()));
            }
            Command::PaneState(state) => {
                self.on_pane_state(&state, view);
                let _ = reply.send("ok\n".into());
            }
            Command::PaneBind { value, pane } => self.bind(value, pane, reply),
            Command::Mode { attention_only } => {
                self.attention_only = attention_only;
                let _ = reply.send("ok\n".into());
            }
            Command::List => {
                let _ = reply.send(format!("{}\n", crate::feed::written()));
            }
            Command::Navigate(verb) => self.navigate(&verb, reply, received, view),
        }
    }

    fn metrics(&self) -> String {
        use std::sync::atomic::Ordering::Relaxed;
        let routes: Vec<_> = self
            .map
            .routes
            .iter()
            .map(|(tty, r)| serde_json::json!({"tty": tty.tty(), "pane": r.wezterm_ids().map(|i| i.2), "window": r.wezterm_ids().map(|i| i.1), "address": r.window.address}))
            .collect();
        format!(
            "{}\n",
            serde_json::json!({"samples": self.confirmations.samples, "failures": self.confirmations.failures, "superseded": self.confirmations.superseded, "stale_route": self.stale_route,
            "max_queue": self.max_queue, "route_count": self.map.routes.len(),
            "routes": routes,
            "received": crate::collector::RECEIVED.load(Relaxed), "dropped": crate::collector::DROPPED.load(Relaxed), "malformed": crate::collector::MALFORMED.load(Relaxed),
            "report_received": crate::report::RECEIVED.load(Relaxed), "report_rejected": crate::report::REJECTED.load(Relaxed),
            "counters": crate::counters::json(), "focus_latency": crate::counters::focus_latency_json()})
        )
    }

    fn on_pane_state(&mut self, state: &PaneState, view: &LiveView) {
        if self.pane_focus.switched(state) {
            let delay_us = state
                .seen_ms
                .and_then(|ms| crate::counters::us_since_unix_ms(ms, SystemTime::now()));
            crate::counters::FOCUS_PANE.arrived(delay_us);
        }
        if let Some(tty) = pane_tty(&self.map.routes, state) {
            let key = Self::key_at(view, Some(tty));
            let current = self.selected.and_then(|k| {
                view.targets
                    .iter()
                    .find(|t| t.key == k)
                    .and_then(|t| t.location)
            });
            let next = match (state.focused, key) {
                (true, key) => Some(key),
                (false, _) if current == Some(tty) => Some(None),
                _ => None,
            };
            if let Some(next) = next {
                self.last_completed = Instant::now();
                self.set_focused(next);
                if self.in_flight == 0 {
                    self.selected = next;
                }
            }
        }
        let bound = remote_bound(&self.link, (state.gui, state.window, state.pane));
        if state.focused {
            self.observed_remote = match *self.focused.borrow() {
                Some(_) => None,
                None => bound.clone(),
            };
        } else if bound.is_some() && self.observed_remote == bound {
            self.observed_remote = None;
        }
        if self.in_flight > 0 {
            return;
        }
        if state.focused {
            self.selected_remote = bound;
        } else if bound.is_some() && self.selected_remote == bound {
            self.selected_remote = None;
        }
    }

    fn bind(&self, value: String, pane: federation::PaneId, client: oneshot::Sender<String>) {
        let hub = self.link.hub.clone();
        tokio::spawn(async move {
            let (reply, answer) = oneshot::channel();
            let sent = hub.try_send(Msg::Bind { value, pane, reply }).is_ok();
            let result = match sent {
                true => tokio::time::timeout(Duration::from_secs(2), answer)
                    .await
                    .ok()
                    .and_then(Result::ok),
                false => None,
            };
            let _ = client.send(match result {
                Some(Ok(())) => "ok\n".into(),
                Some(Err(e)) => format!("error: {e}\n"),
                None => "error: federation unavailable\n".into(),
            });
        });
    }

    fn choose(&self, verb: &Verb, view: &LiveView) -> Option<RowId> {
        let text = verb.text();
        let filtered;
        let candidates =
            if self.attention_only && matches!(verb, Verb::Next | Verb::Prev | Verb::Cycle) {
                filtered = LiveView {
                    version: view.version,
                    generated_at: view.generated_at,
                    omitted: view.omitted,
                    targets: view
                        .targets
                        .iter()
                        .filter(|t| ring_status(t.status, t.suspended) == Status::Permission)
                        .cloned()
                        .collect(),
                };
                &filtered
            } else {
                view
            };
        let remote = self.link.view.borrow().clone();
        let federated = !remote.rows.is_empty()
            || self.selected_remote.is_some()
            || text.starts_with("focus host:");
        if !federated {
            return choose(candidates, self.selected, &text).map(RowId::Local);
        }
        let cursor = self
            .selected_remote
            .clone()
            .map(RowId::Remote)
            .or(self.selected.map(RowId::Local));
        choose_any(
            view,
            &remote.rows,
            cursor.as_ref(),
            &text,
            self.attention_only,
        )
    }

    fn navigate(
        &mut self,
        verb: &Verb,
        reply: oneshot::Sender<String>,
        received: Instant,
        view: &LiveView,
    ) {
        let Some(chosen) = self.choose(verb, view) else {
            let _ = reply.send("error: target unavailable or unknown command\n".into());
            return;
        };
        let Some(wm) = *self.desktop.borrow() else {
            let _ = reply.send(NO_DESKTOP.into());
            return;
        };
        let strategy = wm.focus_strategy();
        let planned = match &chosen {
            RowId::Local(key) => self.plan_local(*key, view, (wm, strategy), received),
            RowId::Remote(key) => self.plan_remote(key, (wm, strategy), received),
        };
        let (release, queued) = oneshot::channel::<()>();
        let wait = self.last_gate.replace(queued);
        let done = self.done.clone();
        self.in_flight += 1;
        self.max_queue = self.max_queue.max(self.in_flight);
        tokio::spawn(async move {
            if let Some(wait) = wait {
                let _ = wait.await;
            }
            let Planned {
                work,
                address,
                route,
                pid,
                local,
                remote,
            } = planned;
            let result = work.await;
            let _ = done.send(Done {
                reply,
                result,
                desktop: (wm, strategy),
                address,
                route,
                pid,
                local,
                remote,
                received,
            });
            let _ = release.send(());
        });
    }

    fn plan_local(
        &mut self,
        key: AgentKey,
        view: &LiveView,
        desktop: (Wm, FocusStrategy),
        received: Instant,
    ) -> Planned {
        self.selected = Some(key);
        self.selected_remote = None;
        let location = view
            .targets
            .iter()
            .find(|t| t.key == key)
            .and_then(|t| t.location);
        let routed = location.and_then(|location| {
            route_for_command(&self.map.routes, location, self.map.sampled, Instant::now())
                .map(|found| (location, found))
        });
        let mut planned = Planned {
            work: Box::pin(async { Err(io::Error::other("terminal/window route unavailable")) }),
            address: None,
            route: None,
            pid: i64::from(key.parts().0),
            local: Some(key),
            remote: None,
        };
        #[cfg(target_os = "macos")]
        if routed.is_none() {
            let pid = key.parts().0;
            planned.work = Box::pin(async move {
                let parent = |pid| crate::sys::stat(pid).ok().flatten().map(|stat| stat.ppid);
                tokio::task::spawn_blocking(move || {
                    crate::wm::activate_owner(pid, parent, crate::sys::macos::activate_app)
                })
                .await
                .map_err(io::Error::other)??;
                Ok(received.elapsed().as_micros())
            });
        }
        if let Some((location, (route, stale))) = routed {
            self.stale_route += u64::from(stale);
            planned.address = Some(route.window.address.clone());
            planned.route = Some(route.clone());
            let raise = multi_window(desktop.1.is_app_level(), &self.map.routes, route);
            let route = route.clone();
            planned.work = Box::pin(async move {
                super::focus(key, location, &route, received, raise, desktop).await
            });
        }
        planned
    }

    fn plan_remote(
        &mut self,
        key: &RemoteKey,
        desktop: (Wm, FocusStrategy),
        received: Instant,
    ) -> Planned {
        self.selected = None;
        self.selected_remote = Some(key.clone());
        let remote = self.link.view.borrow().clone();
        let row = remote.rows.iter().find(|r| r.key == *key);
        let pane = row.and_then(|r| r.pane);
        let route = pane
            .and_then(|(gui, window, pane)| {
                let state = PaneState {
                    gui,
                    window,
                    pane,
                    focused: false,
                    seen_ms: None,
                };
                route_for_command(
                    &self.map.routes,
                    pane_tty(&self.map.routes, &state)?,
                    self.map.sampled,
                    Instant::now(),
                )
            })
            .map(|(route, stale)| {
                self.stale_route += u64::from(stale);
                route.clone()
            });
        let mut planned = Planned {
            work: Box::pin(async { Err(io::Error::other("terminal/window route unavailable")) }),
            address: None,
            route: None,
            pid: key.pid,
            local: None,
            remote: Some(key.clone()),
        };
        match (pane, route) {
            (None, _) => {
                planned.work = match crate::reattach::unbound(row) {
                    Unbound::Reattach => {
                        let key = key.clone();
                        Box::pin(async move {
                            crate::reattach::spawn(crate::config::terminal()?, key).await
                        })
                    }
                    Unbound::Refuse(reason) => {
                        Box::pin(async move { Err(io::Error::other(reason)) })
                    }
                }
            }
            (_, None) => {}
            (_, Some(route)) => {
                planned.address = Some(route.window.address.clone());
                planned.route = Some(route.clone());
                let raise = multi_window(desktop.1.is_app_level(), &self.map.routes, &route);
                planned.work =
                    Box::pin(async move { dispatch(desktop, &route, received, raise).await });
            }
        }
        planned
    }

    pub fn on_done(&mut self, done: Done, active: Option<String>) {
        self.in_flight -= 1;
        self.last_completed = Instant::now();
        let Done {
            reply,
            result,
            address,
            route,
            pid,
            local,
            remote,
            received,
            desktop: (wm, strategy),
        } = done;
        let dispatch_us = match result {
            Ok(dispatch_us) => dispatch_us,
            Err(e) => {
                self.confirmations.failures += 1;
                let _ = reply.send(format!("error: {e}\n"));
                return;
            }
        };
        self.set_focused(local);
        self.observed_remote = remote;
        match (strategy.confirm(), address, route) {
            (Confirm::PollRoute, Some(address), Some(route)) => {
                self.begin_verify(Pending::new(address, pid, dispatch_us, received), route, wm);
            }
            (Confirm::ActiveWindowEvent, Some(address), _) => {
                self.confirmations.begin(
                    Pending::new(address, pid, dispatch_us, received),
                    active.as_deref(),
                    Instant::now(),
                );
            }
            _ => self.confirmations.assume(dispatch_us, pid),
        }
        let _ = reply.send("ok\n".into());
    }

    fn begin_verify(&mut self, mut pending: Pending, route: Route, wm: Wm) {
        // The check settles it; the deadline, counted from now, only catches a check that never answers.
        let received = pending.received;
        let until = Instant::now() + VERIFY_FOR;
        pending.deadline = until + CHECK_SLACK;
        self.confirmations.begin(pending, None, Instant::now());
        let verified = self.verified.clone();
        if let Some(previous) = self.verifying.take() {
            previous.abort();
        }
        self.verifying = Some(
            tokio::spawn(async move {
                let _ = verified.send((received, verify(wm, &route, until).await));
            })
            .abort_handle(),
        );
    }
}
