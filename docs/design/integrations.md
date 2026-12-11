# Integrations

What switchboard integrates with, and the terminal and window-manager seams
behind it.

## 1. Inventory

### Harnesses (status evidence)

| Integration | Status |
|---|---|
| Claude hooks | yes |
| Claude artifact scan (children, usage) | yes |
| Codex hooks | yes, cwd fallback for app-server hooks |
| Codex app-server observer (turn end, failure, usage limit) | yes, read-only |
| Codex transcript poll / usage | rollout tail for run start, end and usage limit; usage comes from the app-server |
| Pi extension (lifecycle, dialogs) | yes |
| Pi usage and session-file naming | usage yes; names from `session_name` |
| OpenCode TUI plugin (lifecycle, dialogs) | yes, installed by hand; no usage, children, summaries or tool processes |
| herdr status (agents with no adapter: Cursor, …) | yes for tracked agents' panes; no sessions for agents without an adapter |
| Usage-limit status (StopFailure classification) | yes |

Codex run ends and usage limits have two sources besides the hooks. The
app-server observer (`src/codex.rs`) and the rollout tail (`codex_limits` in
`src/codex/rollout.rs`) both emit `RunEnd` and `RunLimited` for the same root. The
observer emits each turn's outcome once. The rollout tail emits only the
newest event in the bytes it has not read. The second report of a limit does
not open a second span: a limit span opens only when none is open, and a late
limit that is older than a newer root run is ignored. `tests/limit.rs` covers
both cases.

### Terminals (pane locate + activate)

| Terminal | Status |
|---|---|
| WezTerm | yes, own Lua module |
| tmux (with outer-terminal bridge) | yes |
| herdr (client/server; `HostTTY` bridge) | yes |
| foot | yes |
| Alacritty | yes |
| kitty | yes |
| Ghostty | no |
| Terminal.app (macOS, over AppleScript) | yes |

On macOS WezTerm, Terminal.app, kitty and tmux are built. foot, Alacritty and
herdr are Linux only.

### Window managers (windows, focus, events)

| WM | Status |
|---|---|
| Hyprland (Lua and legacy dispatch) | yes |
| sway / i3 (i3 IPC) | yes |
| niri (niri IPC) | yes |
| X11 / EWMH | yes |
| KWin on Plasma Wayland (scripts over D-Bus via `busctl`) | yes |
| Accessibility on macOS (with app activation) | yes |
| none detected | sessions and status only; focus commands answer `no desktop session yet` |

### Consumers and services

| Integration | Status |
|---|---|
| Waybar circles and chips | `examples/waybar.jsonc` |
| Polybar | `switchboard bar polybar` |
| eww / i3blocks | recipes in [bars.md](../bars.md) |
| Terminal renderer | `switchboard watch`; stdout board when on a tty |
| Picker (`pick` for fzf/rofi) | `switchboard pick`, `waybar-actions.py picker` |
| macOS menu-bar board and global hotkeys | `switchboard ui`, `switchboard keys` |
| Attention cycling by urgency layer | yes |
| SSH federation (remote hosts, local pane binding) | yes |
| User activity edges (`activity idle|active`, hypridle) | yes |
| `explain` / `diagnose` | `explain [--tasks] PID`, `metrics` |
| History / timeline | web dashboard |
| Pricing cache, billing route | provider-reported cost only |
| Project naming (`name` abbrev/full) | `projects.json` short/full |

## 2. Seam design

The shape is `root pid → tty → pane → window`. Backends are `match` arms on
two enums. There are no traits and no plugin layer.

### Records

The snippets leave out derives and the `cfg` attributes. See `src/terminal/mod.rs`,
`src/route.rs` and `src/wm/`.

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
    WezTerm { socket: Option<PathBuf>, gui: Option<i64>, window: u64, pane: u64 },
    Kitty { socket: PathBuf, window: u64 },
    Window,                                                  // pty owner: the window is the pane
    Tmux { socket: PathBuf, pane: String, client: String },  // pane is "%3"
    Herdr { socket: PathBuf, pane: String },                 // Linux
    HerdrApp { socket: PathBuf, terminal: String, pane: String },  // herdr desktop app
    AppleTerminal { window: u64, tty: String },              // macOS
}

pub enum WindowHint {
    Marker(Marker),  // WezTerm: the `[sbw:GUI:WINDOW]` title marker
    Tag(String),     // window tag or title suffix, matched exactly
    Pid(i32),        // one window per process
    HostTty(i32),    // multiplexer client: resolve through the outer terminal
}

pub struct Window {
    pub address: String,         // opaque, backend-owned
    pub pid: i32,
    pub class: String,
    pub title: String,
    pub tag: Option<String>,
    pub workspace: i64,          // 0 = unknown, negative = special
    pub at: (i64, i64),
    pub focused: bool,
}
```

### Backends

```rust
// Linux
pub enum Terminal { WezTerm, Kitty, Foot, Alacritty, Tmux, Herdr, HerdrApp }
pub enum Wm { Hyprland, X11, I3 }          // sway speaks the i3 protocol

// macOS
pub enum Terminal { WezTerm, Kitty, Tmux, HerdrApp, AppleTerminal }
pub enum Wm { Accessibility }              // published as "macos"
```

`Wm::detect()` returns `Option<Wm>`. `None` means no desktop was found; there
is no `Wm::None` variant.

Each enum has its functions written as `match` arms:

- `Terminal::available()` and `Wm::available()` — a cheap probe with no side
  effects (a binary on `PATH`, an env var, a socket, or a running process).
- `Terminal::panes(&windows)` and `Wm::windows()` — one enumeration per refresh,
  never per tty.
- `Terminal::activate(&PaneHandle)` and `Wm::focus(&str)` — run only on the
  command path.

`wm::watch_layout` is the event source. It signals layout changes and
publishes the active window address. A change triggers a refresh.

### Join

One pure function in `src/route.rs`:

```rust
pub fn join(panes: &[Pane], windows: &[Window]) -> HashMap<Location, Route>

pub struct Route {
    pub chain: Vec<Pane>,   // outermost first: wezterm pane, then tmux pane
    pub window: Window,
}
```

A pane with a `Marker`, `Tag` or `Pid` hint takes the one window that matches
it. A `HostTty` hint resolves through the pane on the host tty, at most two
levels deep. An ambiguous match produces no route. It never guesses. On macOS
a window can stand for a whole app; one exact window beats it, and it is used
when no single exact window matches.

Placement and focus come from the route: the window's workspace and position,
the innermost pane's position, and `focused` when the window and every pane in
the chain are focused. Focus comes from the backend's own focused-pane answer,
not from per-tab `is_active`, so focus does not flash.

### Focus

`FocusStrategy` is chosen once from the desktop.

- Hyprland, i3/sway and X11: activate each pane in the chain, outermost first,
  and focus the window, concurrently. Hyprland confirms from its active-window
  event. i3/sway and X11 report nothing, so the focus is assumed.
- macOS: activate the panes first, then the app, so the app comes up showing
  the pane. A terminal that raises its own window (Terminal.app) is not
  activated again. The result is confirmed by polling the route.

A backend with `PaneHandle::Window` has no pane step.

### Detection and composition

Terminals compose: tmux inside WezTerm, herdr inside foot. A refresh asks
every terminal that owns a listed window, and tmux and herdr when installed.
Only one WM is active. On Linux the order is `HYPRLAND_INSTANCE_SIGNATURE`,
then `SWAYSOCK`/`I3SOCK`, then a Hyprland instance found on disk, then
`DISPLAY`, then none. On macOS it is always `Accessibility`. The desktop does not
change while the daemon runs. If another one appears, the daemon logs it and
exits so that the service manager restarts it. The stack is published in
`live.json` as `capabilities`.

### Latency rules

- Enumeration, the join, and placement stay in the refresh task, off the command path.
- A command uses the cached route.
- Events trigger refreshes. Polling is only a backstop.
- Subprocess calls and WM socket requests time out after 750 ms.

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
  personal titles and paths are scrubbed.
- **Subprocess fakes.** For command construction and timeouts, a fake binary
  earlier on `PATH` records its argv and replays a fixture. That covers
  `activate` and `focus` without touching the desktop.
- **Latency.** `switchboard metrics` reports dispatch and verification times.
  `scripts/nav-latency` and `scripts/verify-focus.py` measure them on a live
  desktop. There is no per-backend gate.
