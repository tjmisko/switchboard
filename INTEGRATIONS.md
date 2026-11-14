# Integrations: parity with the Go version

Plan for reaching parity with `the Go version`'s integrations, and for
the terminal and window-manager seams that make it possible. Written
2026-11-05 against the Go version `main` and switchboard `1e67054`.

## 1. Inventory

What the Go version integrates with, and where switchboard stands.

### Providers (status evidence)

| Integration | the Go version | switchboard |
|---|---|---|
| Claude hooks | yes | yes |
| Claude artifact scan (children, usage) | yes | yes |
| Codex hooks | yes | yes, cwd fallback for app-server hooks |
| Codex app-server observer (turn end, failure, usage limit) | yes | yes, read-only |
| Codex transcript poll / usage | yes | rollout tail for run start, end and usage limit; usage comes from the app-server |
| Pi extension (lifecycle, dialogs) | yes | yes |
| Pi usage and session-file naming | yes | usage yes; names from `session_name` |
| herdr status (agents with no adapter: OpenCode, Cursor, …) | yes | yes for tracked agents' panes; no sessions for agents without an adapter |
| Usage-limit status (StopFailure classification) | yes | yes |

### Terminals (pane locate + activate)

| Terminal | the Go version | switchboard | Installed here |
|---|---|---|---|
| WezTerm | yes, own Lua module | yes, own Lua module | yes |
| tmux (with outer-terminal bridge) | yes | yes | 3.7c |
| herdr (client/server; `HostTTY` bridge) | yes | yes | 0.9.1 |
| foot | yes (pty owner, `--toplevel-tag`) | yes | 1.27 |
| Alacritty | yes (pty owner) | yes | yes |
| kitty | planned, ready | yes | 0.47.4 |
| Ghostty | blocked upstream | no | no |

### Window managers (windows, focus, events)

| WM | the Go version | switchboard | Installed here |
|---|---|---|---|
| Hyprland (Lua and legacy dispatch) | yes | yes | yes |
| sway / i3 (i3 IPC) | yes | yes | i3 only, no X server to nest it |
| X11 / EWMH | yes | yes | no Xvfb/Xephyr |
| none (Observe only) | yes | yes | — |

### Consumers and services

| Integration | the Go version | switchboard |
|---|---|---|
| Waybar circles + bottom chips | yes | yes |
| Polybar | `switchboard-polybar` streaming client | `switchboard bar polybar` |
| eww / i3blocks | jq recipes over `state.json` | recipes in `LIVE.md` |
| Terminal renderer (`claude-tui`) | yes | `switchboard watch`; stdout board when on a tty |
| Picker (`pick` for fzf/rofi) | yes | `switchboard pick`, `waybar-actions.py picker` |
| Attention cycling by urgency layer | yes | yes |
| SSH federation (remote hosts, local pane binding) | yes | yes |
| User activity edges (`activity idle|active`, hypridle) | yes | yes |
| `explain` / `diagnose` | yes | `explain PID`, `metrics` |
| History / timeline | CLI + files | web dashboard |
| Pricing cache, billing route | yes | provider-reported cost only |
| Project naming (`name` abbrev/full) | yes | `projects.json` short/full |

The one hidden dependency: the Go version's WezTerm route needed the `[sbw:PID:WINDOW]`
title marker from the Go version's `switchboard.lua`, which also calls
`switchboard-ctl pane-bind` and `pane-state`. Retiring the Go version would break
those callbacks. That made owning the Lua module the first piece of work.
`integrations/wezterm/switchboard.lua` now supplies the marker and both callbacks.

## 2. Seam design

D15 already fixes the shape: `root pid → tty → pane → window`, more backends
as `match` arms. This section makes that concrete without adding traits or a
plugin layer.

### Records

```rust
pub struct Pane {
    pub tty: i32,                // join key (rdev of the slave)
    pub terminal: Terminal,      // backend that produced it
    pub handle: PaneHandle,      // what activate() needs
    pub window: WindowHint,      // how to find its WM window
    pub focused: bool,           // focused in its terminal, not just active in its tab
    pub tab: u64, pub col: u64, pub row: u64,
    pub title: String,
}

pub enum PaneHandle {
    WezTerm { socket: PathBuf, pane: u64 },
    Tmux { socket: PathBuf, pane: String },   // "%3"
    Kitty { socket: PathBuf, window: u64 },
    Herdr { pane: String },
    Window,                                   // pty owner: the window is the pane
}

pub enum WindowHint {
    Tag(String),     // xdgTag or title marker, matched exactly
    Pid(i32),        // one window per process
    HostTty(i32),    // multiplexer client: resolve through the outer terminal
}

pub struct Window {
    pub address: String,         // opaque, backend-owned
    pub pid: i32,
    pub title: String,
    pub tag: Option<String>,
    pub workspace: i64,          // 0 = unknown, negative = special
    pub at: (i64, i64),
    pub focused: bool,
}
```

### Backends

```rust
pub enum Terminal { WezTerm, Tmux, Herdr, Kitty, Foot, Alacritty }
pub enum Wm { Hyprland, I3, X11, None }    // sway speaks the i3 protocol
```

Each enum has three functions, written as `match` arms:

- `available()` — a cheap probe with no side effects (env var, socket, or process).
- `panes()` / `windows()` — one enumeration per refresh, never per tty.
- `activate(&PaneHandle)` / `focus(&str)` — runs only on the command path.

The WM also gets `events() -> Stream<WmEvent>` with three kinds: layout
changed, focus changed, and window closed. The current Hyprland socket2 reader
becomes the first arm.

### Join

One pure function replaces `join_for_gui`:

```rust
pub fn join(panes: &[Pane], windows: &[Window]) -> HashMap<i32, Route>

pub struct Route {
    pub chain: Vec<Pane>,   // outermost first: wezterm pane, then tmux pane
    pub window: Window,
}
```

The ladder, in order: an exact tag, then a unique pid, then `HostTty`
(recursive, depth ≤ 2). An ambiguous match produces no route. It never guesses.
Placement and focus come out of the same function: the window's workspace and
position, the innermost pane's position, and `focused` when the window and
every pane in the chain are focused. This keeps today's fix for focus
flashing: focus comes from the backend's own focused-pane answer, not from
per-tab `is_active`.

### Focus

`wm.focus(window)`, then `activate` each pane in the chain from outermost to
innermost, then verify against a fresh focused-pane read, as today. A backend
with `PaneHandle::Window` skips the pane step.

### Detection and composition

At startup, and again when a refresh fails, probe every terminal and every WM.
All available terminals run on each refresh in parallel, because they compose:
tmux inside WezTerm, herdr inside foot. Only one WM is active. The order is
`HYPRLAND_INSTANCE_SIGNATURE`, then `SWAYSOCK`/`I3SOCK`, then `DISPLAY`, then
none. The chosen stack is published in `live.json` as `capabilities`.

### Latency rules (unchanged)

- Enumeration, the join, and placement stay in the refresh task, off the command path.
- A command uses the cached route. A missing route triggers one bounded refresh.
- Events trigger refreshes. Polling is only a backstop.
- Each backend gets a 750 ms subprocess timeout and caps on how many sockets
  it will enumerate.

## 3. Phases

Each phase is one reviewable change, or a few. A phase is done when its tests
pass and its live check has passed on this machine.

### Phase 0 — Own the WezTerm integration

1. Write `integrations/wezterm/switchboard.lua`. It emits the same title marker
   plus `[sbp:PANE]`, with no callbacks into `switchboard-ctl`.
2. Add an `switchboard pane-state <gui> <window> <pane> <focused>` command. It
   updates focus immediately and replaces the `list-clients` poll on tab
   switches. The poll stays as a fallback.
3. Add an `install-hooks.sh wezterm` target. It prints the two lines to add
   to `wezterm.lua` and does not edit the file.

Done when the Go version's `switchboard.lua` can be removed and focus, cycling
and the chip highlight still work.

### Phase 1 — Extract the seams, behavior unchanged

1. Add the `Pane`, `Window` and `Route` records and the `Terminal::WezTerm`
   and `Wm::Hyprland` arms, moved out of `nav.rs`, `terminal.rs` and `wm.rs`.
2. Replace `join_for_gui` and `focused_tty` with `join`.
3. Add `Wm::None`. Without a WM, everything stays observable and focus
   returns `unsupported`.

Done when all current tests and the live focus check (`verify-focus.py`) pass
unchanged.

### Phase 2 — pty-owner terminals: foot, Alacritty

1. Find the terminal pid from the pty master (`/proc/<pid>/fdinfo`,
   `tty-index`), cached for 250 ms.
2. foot: use `WindowHint::Tag` from `--toplevel-tag` when it is set, and
   `Pid` otherwise. Alacritty: `Pid` only.
3. `PaneHandle::Window`. A single process with several windows (foot server
   mode, `alacritty msg`) gives no route.

### Phase 3 — tmux

1. Enumerate with `tmux -S <socket> list-panes -a -F` (pane id, tty, client
   tty, active, geometry) for every running server. Find servers from their
   processes rather than a directory. A `tmux` process whose parent is not a
   tmux client is a server, and its listening socket is the unix socket in
   `/proc/<pid>/fd` whose inode appears in `/proc/net/unix`. This covers the
   default directory, `-L name`, `-S /any/path` and `TMUX_TMPDIR` without
   configuration. Scanning `/tmp/tmux-$UID/*` would miss the last two.
2. Use `WindowHint::HostTty(client tty)`, which resolves through Phase 1's
   chain. Activate with `select-window` plus `select-pane`, plus
   `switch-client` when needed.
3. Optional: a control-mode (`-C`) subscription for focus edges. Leave it out
   until polling is measured as too slow.

### Phase 4 — herdr

1. Use the herdr client socket for panes and focus (`pane.focus`), with
   `HostTty` for the outer window.
2. Ingest herdr's agent status as a new evidence kind. For a pane herdr owns,
   herdr's status wins over hook evidence. Hooks still supply session
   binding, children and usage for those panes.

### Phase 5 — kitty

1. Use `kitty @ --to unix:<socket> ls` for windows, tabs and `is_focused`, and
   `focus-window --match id:N` to activate.
2. The socket comes from `listen_on` (the default `kitty.conf` on Omarchy
   enables it). `SWITCHBOARD_KITTY_SOCKET` adds a path template with `{pid}`.

### Phase 6 — i3 / sway

1. Talk to the i3 IPC socket directly, with no new crate: `GET_TREE`, the
   `[con_id=N] focus` command, and `SUBSCRIBE ["window","workspace"]` for
   events.
2. A window's workspace is its ancestor workspace `num`. The scratchpad
   counts as a special workspace.
3. Fixtures are hand-written from the i3 IPC documentation, with no live
   session.

### Phase 7 — X11 / EWMH

1. Read `_NET_CLIENT_LIST`, `_NET_WM_PID`, `_NET_WM_DESKTOP` and
   `_NET_ACTIVE_WINDOW`, and focus by sending a `_NET_ACTIVE_WINDOW` client
   message. For events, watch `PropertyNotify` on the root window.
2. Choose a dependency: `x11rb` (pure Rust, about 1 MB) or subprocesses
   (`xprop -spy`, `wmctrl`). Prefer `x11rb`, because subprocesses cost a fork
   per focus.

### Phase 8 — Consumers

1. Version the `live.json` contract (`v: 2`) and add `capabilities`, the
   per-target `workspace`, and a status name next to the code. Document it in
   `LIVE.md`.
2. Polybar: an `switchboard bar polybar` output mode reading the published file,
   plus `examples/polybar.ini`.
3. eww and i3blocks: jq recipes in `LIVE.md`.
4. Terminal renderer: `switchboard watch` draws the live view in any terminal,
   including over SSH. It reuses `print_board`.
5. Picker: `switchboard pick` prints token, label, workspace and cwd for fzf/rofi.
   This replaces the Python picker.

### Phase 9 — Attention parity

Port the Go version's urgency-layer rule: move to the most urgent populated
layer; if already there, cycle its peers; unknown sessions are excluded. It is
a pure function over the ordered live view, so it is cheap to test
exhaustively.

### Phase 10 — Services

1. **Codex app-server observer.** Turn end, turn failure and usage-limit
   evidence. It is read-only. Usage is keyed by message id, like Claude's.
2. **Pi usage.** Add a `Usage` hook to the Pi extension. Ingest already
   accepts keyed usage records.
3. **Usage-limit status.** Classify the reason for `StopFailure` and
   `RunFailed`. Display it as its own state, not as a generic failure.
4. **Activity edges.** `switchboard activity idle|active`, wired to hypridle. It
   feeds the dashboard's operator activity.
5. **`switchboard explain <pid>`.** Report the deciding evidence, its age, and the
   spans that lost.
6. **Project naming.** A small override file (cwd to short and full names),
   read at discovery.
7. **SSH federation.** This is the largest item; it has its own phase (11).

### Phase 11 — SSH federation

Each host's daemon stays the only authority for its own sessions. The client
only reads remote state and binds local panes.

1. **Stream.** `switchboard stream` writes one complete `live.json` v2 snapshot
   per line to stdout whenever the view changes, plus a heartbeat every 10 s.
   It reads the published view, so a slow SSH reader never touches the store.
2. **Subscription.** The client runs one `ssh -T -o BatchMode=yes host switchboard
   stream` per configured host, in its own task, and keeps only the latest
   snapshot. When the transport drops, it marks the host stale (rows shown
   greyed out) and reconnects with backoff. A host that stays stale past a
   bound drops out of the view. It never blocks the local store.
3. **Identity.** Remote rows are keyed `(host, boot, pid, starttime)`.
   Selectors gain `host:<name>:` as a prefix. A remote ProcessKey is never
   compared with a local one.
4. **Binding a remote session to a local pane.** The remote daemon writes one
   bounded OSC 1337 `SetUserVar=SWITCHBOARD_SESSION=<host:key>` into the session's
   own tty when it binds. The local WezTerm Lua (Phase 0) sees the user var in
   the exact local pane showing that SSH session and calls `switchboard pane-bind
   <host:key> <gui> <window> <pane>`. Other terminals get no remote binding at
   first; tmux could add it later with `set-option -p @switchboard`.
5. **Order and placement.** A remote row sorts by the local window and pane
   that display it, from the binding. Unbound remote rows go after local
   unplaced rows, then by host.
6. **Focus.** Focusing a bound remote row is ordinary local navigation to the
   bound pane. Unbound remote rows can be seen but not focused.
7. **Status.** Remote status, attention and children pass through unchanged.
   `$mod+a` and cycling include remote rows.
8. **Config.** `~/.config/switchboard/hosts` holds one host per line, as an
   `ssh_config` alias. No credentials are stored, and no ports are opened.
9. **Tests.** Fixture streams cover truncated lines, oversized snapshots,
   reordered and duplicate versions, and a host dropping mid-line. Binding
   tests cover a stale `starttime` and a user var naming an unknown host. A
   loopback test runs `switchboard stream` as a child process instead of over SSH,
   so no network is needed.

### Phase 12 — macOS navigation

macOS needs a different backend for each seam. The join and the records stay
the same.

1. **Processes.** Enumerate with `sysctl(KERN_PROC_ALL)` and read cwd and tty
   with `proc_pidinfo`. `starttime` comes from `kp_proc.p_starttime`. The boot
   identity comes from `kern.bootsessionuuid`.
2. **Death.** Use kqueue `EVFILT_PROC` with `NOTE_EXIT`, one registration per
   root. This replaces the pidfd.
3. **Window manager (`Wm::MacOs`).** Use `CGWindowListCopyWindowInfo` for
   windows (owner pid, bounds, title) and the Accessibility API for focus
   (`AXUIElementPerformAction(kAXRaiseAction)` plus app activation). This
   needs the user to grant Accessibility permission once. Without it, the
   backend reports Observe only. For events, use `NSWorkspace` app-activation
   notifications plus AX observers on terminal apps. Poll as the backstop.
4. **Workspaces.** Spaces have no public API, so `workspace` is unknown and
   order falls back to on-screen position (display, then x, then y). yabai
   and AeroSpace expose workspaces over their own CLIs/sockets. Add them as
   optional `Wm` arms later.
5. **Terminals.** WezTerm and kitty work through the same CLIs on macOS. For
   iTerm2 and Terminal.app, AppleScript can select a tab by tty. Treat those
   as their own arm, after WezTerm.
6. **Dependencies.** Use `objc2` plus its framework crates, behind
   `#[cfg(target_os = "macos")]` only. Linux builds do not change.
7. **Tests.** Fixtures only on this machine: captured window lists and sysctl
   records. CI runs `cargo check --target aarch64-apple-darwin`. Live
   acceptance needs a Mac.

Pricing and the billing route are left out on purpose. D-level scope says
cost is provider-reported only, so they need a decision before any work.

## 4. Order and rationale

Phase 0 comes first: it removes the last runtime dependency on the Go version,
and federation's pane binding builds on its Lua. Phase 1 must come before
any other backend. After that, the backend order follows daily use and how
easily fixtures can be captured here: tmux (3), foot and Alacritty (2),
kitty (5), herdr (4), then i3 (6) and X11 (7) from hand-written fixtures.
Consumers (8), including `live.json` v2, and attention (9) can run in
parallel with the backends after Phase 1. Federation (11) needs Phases 0 and
8. macOS (12) needs Phase 1 and can start any time after it.

## 5. Tests

Per backend:

- **Fixture tests.** Real `list`/`ls`/`GET_TREE` output captured on this
  machine and checked into `tests/fixtures/<backend>/`. They cover parsing,
  pane position, focused pane, and an ambiguous window giving no route.
- **Contract tests**, the same for every arm: an unknown tty gives no pane
  without an error; a missing binary or socket gives `available() == false`
  with no hang; a malformed response gives an error, not a panic; a slow
  response hits the timeout.
- **Join tests.** Nested chains (tmux in WezTerm, herdr in foot), depth
  limits, cycles in `HostTty`, and duplicate tags.
- **No live windows.** Tests never open, move or focus windows. Backends are
  tested from fixtures alone. Real CLI output is captured read-only (`list`,
  `ls`, `GET_TREE` against what is already open) and checked in after the
  personal titles and paths are scrubbed. An optional read-only probe,
  `switchboard probe <backend>`, prints the detected stack and the routes it would
  use, without dispatching focus.
- **Subprocess fakes.** For command construction and timeouts, a fake binary
  earlier on `PATH` records its argv and replays a fixture. That covers
  `activate` and `focus` without touching the desktop.
- **Latency.** Each backend's refresh and dispatch are timed in the probe and
  the fakes. The goal is full functionality first, then the lowest latency the
  backend allows. There is no per-backend gate yet.

## 6. Decisions (2026-11-05)

1. **Fixtures only.** No test or check opens, moves or focuses a window. i3,
   X11 and macOS are tested from fixtures alone.
2. **tmux servers** are found from their processes, not from a directory.
3. **herdr wins** over hooks for status on panes it owns.
4. **`live.json` v2** may break v1. Waybar moves with it.
5. **SSH federation** is planned (Phase 11).
6. **macOS navigation** is in scope (Phase 12).
7. **Done means it works,** at the lowest latency the backend allows. There
   is no latency gate per backend yet.
