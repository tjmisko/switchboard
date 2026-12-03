//! Handles desktop focus dispatch and confirmation

use crate::{nav::raise_tty, route::Route, terminal::Pane, wm::Wm};
use std::{future::Future, io};

/// Focus strategy: how a desktop brings a session forward and how the result is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusStrategy {
    #[cfg(target_os = "linux")]
    ExactWindow,
    #[cfg(target_os = "linux")]
    ExactWindowUnreported,
    /// Some windows stand for whole applications, which changes how navigation works:
    /// panes join a window by GUI pid as well as by title tag, each pane is activated
    /// before its app so the app comes up showing it, a focus is confirmed by
    /// `nav::verify` (front-most app and every pane active) rather than by address,
    /// and an app-level route of a multi-window GUI also asks the terminal's integration
    /// to raise the window (`SWITCHBOARD_FOCUS`).
    #[cfg(target_os = "macos")]
    AppLevel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Confirm {
    ActiveWindowEvent,
    PollRoute,
    Assume,
}

pub const NO_DESKTOP: &str = "error: no desktop session yet\n";

impl FocusStrategy {
    pub fn confirm(self) -> Confirm {
        match self {
            #[cfg(target_os = "linux")]
            FocusStrategy::ExactWindow => Confirm::ActiveWindowEvent,
            #[cfg(target_os = "linux")]
            FocusStrategy::ExactWindowUnreported => Confirm::Assume,
            #[cfg(target_os = "macos")]
            FocusStrategy::AppLevel => Confirm::PollRoute,
        }
    }

    pub fn is_app_level(self) -> bool {
        match self {
            #[cfg(target_os = "linux")]
            FocusStrategy::ExactWindow | FocusStrategy::ExactWindowUnreported => false,
            #[cfg(target_os = "macos")]
            FocusStrategy::AppLevel => true,
        }
    }

    #[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
    pub async fn dispatch(self, wm: Wm, route: &Route, raise: bool) -> io::Result<()> {
        match self {
            #[cfg(target_os = "linux")]
            FocusStrategy::ExactWindow | FocusStrategy::ExactWindowUnreported => {
                exact_window_with(route, activate_pane, |address| async move {
                    wm.focus(&address).await
                })
                .await
            }
            #[cfg(target_os = "macos")]
            FocusStrategy::AppLevel => app_level(wm, route, raise).await,
        }
    }
}

async fn activate_pane(pane: Pane) -> io::Result<()> {
    pane.terminal.activate(&pane.handle).await
}

async fn activate_chain<P, PF>(route: &Route, activate: &P) -> io::Result<()>
where
    P: Fn(Pane) -> PF,
    PF: Future<Output = io::Result<()>>,
{
    for pane in &route.chain {
        activate(pane.clone()).await?;
    }
    Ok(())
}

pub async fn exact_window_with<P, PF, W, WF>(
    route: &Route,
    activate: P,
    focus_window: W,
) -> io::Result<()>
where
    P: Fn(Pane) -> PF,
    PF: Future<Output = io::Result<()>>,
    W: FnOnce(String) -> WF,
    WF: Future<Output = io::Result<()>>,
{
    tokio::try_join!(
        activate_chain(route, &activate),
        focus_window(route.window.address.clone())
    )?;
    Ok(())
}

pub async fn app_level_with<P, PF, W, WF>(
    route: &Route,
    activate: P,
    raises_own_window: impl Fn(&Pane) -> bool,
    focus_window: W,
) -> io::Result<()>
where
    P: Fn(Pane) -> PF,
    PF: Future<Output = io::Result<()>>,
    W: FnOnce(String) -> WF,
    WF: Future<Output = io::Result<()>>,
{
    // The pane first, so the app activation brings forward the window that holds it.
    activate_chain(route, &activate).await?;
    // A terminal that raises its own window has activated itself; activating it
    // again could bring forward its front window on the current Space instead.
    if !route.chain.iter().any(raises_own_window) {
        focus_window(route.window.address.clone()).await?;
    }
    Ok(())
}

pub async fn app_level(wm: Wm, route: &Route, raise: bool) -> io::Result<()> {
    wm.expect_focus_change();
    app_level_with(
        route,
        activate_pane,
        |pane| pane.terminal.raises_own_window(),
        |address| async move { wm.focus(&address).await },
    )
    .await?;
    raise_window(route, raise).await;
    Ok(())
}

/// Best effort: only a WezTerm that loads `integrations/wezterm/switchboard.lua` answers.
pub async fn raise_window(route: &Route, raise: bool) {
    let Some(tty) = raise_tty(route, raise) else {
        return;
    };
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let _ = tokio::task::spawn_blocking(move || {
        let token = crate::announce::focus_token().ok()?;
        let path = crate::announce::tty_path(tty)?;
        crate::announce::write_to(
            &path,
            &crate::announce::focus_var(&token, &nonce.to_string()),
        )
        .ok()
    })
    .await;
}
