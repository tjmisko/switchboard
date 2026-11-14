# Integrations

What switchboard integrates with, and the terminal and window-manager seams
behind it.

## 1. Inventory

### Providers (status evidence)

| Integration | switchboard |
|---|---|
| Claude hooks | yes |
| Claude artifact scan (children, usage) | yes |
| Codex hooks | yes, cwd fallback for app-server hooks |
| Codex app-server observer (turn end, failure, usage limit) | yes, read-only |
| Codex transcript poll / usage | rollout tail for run start, end and usage limit; usage comes from the app-server |
| Pi extension (lifecycle, dialogs) | yes |
| Pi usage and session-file naming | usage yes; names from `session_name` |
| herdr status (agents with no adapter: OpenCode, Cursor, …) | yes for tracked agents' panes; no sessions for agents without an adapter |
| Usage-limit status (StopFailure classification) | yes |

### Terminals (pane locate + activate)

| Terminal | switchboard | Installed here |
|---|---|---|
| WezTerm | yes, own Lua module | yes |
| tmux (with outer-terminal bridge) | yes | 3.7c |
| herdr (client/server; `HostTTY` bridge) | yes | 0.9.1 |
| foot | yes | 1.27 |
| Alacritty | yes | yes |
| kitty | yes | 0.47.4 |
| Ghostty | no | no |

### Window managers (windows, focus, events)

| WM | switchboard | Installed here |
|---|---|---|
| Hyprland (Lua and legacy dispatch) | yes | yes |
| sway / i3 (i3 IPC) | yes | i3 only, no X server to nest it |
| X11 / EWMH | yes | no Xvfb/Xephyr |
| none (Observe only) | yes | — |

### Consumers and services

| Integration | switchboard |
|---|---|
| Waybar circles + bottom chips | yes |
| Polybar | `switchboard bar polybar` |
| eww / i3blocks | recipes in `LIVE.md` |
| Terminal renderer (`claude-tui`) | `switchboard watch`; stdout board when on a tty |
| Picker (`pick` for fzf/rofi) | `switchboard pick`, `waybar-actions.py picker` |
| Attention cycling by urgency layer | yes |
| SSH federation (remote hosts, local pane binding) | yes |
| User activity edges (`activity idle|active`, hypridle) | yes |
| `explain` / `diagnose` | `explain PID`, `metrics` |
| History / timeline | web dashboard |
| Pricing cache, billing route | provider-reported cost only |
| Project naming (`name` abbrev/full) | `projects.json` short/full |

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

## 3. Tests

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
