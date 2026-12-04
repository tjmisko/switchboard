# Architecture

One daemon, CLI and dashboard run on both OSes; the platform work sits at the
edges, and the layers depend downward only.

- `src/sys/` is the OS boundary: processes, exits and runtime paths on both,
  and on macOS the desktop (front-most app, activation, Accessibility, hotkeys).
  Each OS answers the whole API, so no other module carries a `#[cfg]` for a
  process or desktop fact.
- `wm/` models windows: Hyprland, i3 and Sway, and X11 on Linux; on macOS the
  WezTerm GUIs and Terminal.app as `Wm::Accessibility`. `terminal/` models panes, with
  one adapter per terminal (`wezterm.rs`, `kitty.rs`, `apple_terminal.rs`,
  `herdr_app.rs`); `mux/` holds tmux and herdr. `nav/` joins
  windows and panes into routes and dispatches focus.
- The bars are the front ends. `present/` turns the live view into rows;
  `bar/` prints them for any status bar (`switchboard bar --format`), and
  `board/` draws them itself, in the macOS menu bar (`board/macos.rs`) or,
  with the `bar` feature, on a Wayland layer surface (`board/wayland.rs`).
  `keys.rs` parses hotkey bindings and `sys` registers them.
- Everything else is the shared core: events in (`collector.rs`, `hook.rs`,
  `report.rs`), state and history (`model/`, `history/`), and the live view
  and timeline out (`view.rs`, `feed.rs`, `web.rs`).

The other notes here:

- [glossary.md](glossary.md): the key terms, their types and what each guarantees.
- [integrations.md](integrations.md): what is integrated, and the terminal and
  window-manager seams.
- [backfill.md](backfill.md): how old transcripts are read without loading them
  into the daemon.
- [workflows.md](workflows.md): how a Claude workflow run is seen as live.
- [dashboard.md](dashboard.md): the dashboard's metrics and rendering rules.
- [federation.md](federation.md): why the federation stream is JSON snapshots.
