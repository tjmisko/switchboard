---
name: switchboard
canonical: Switchboard
short: sb
aliases:
  - switchboard
---

# Switchboard

Linux and macOS agent discovery, keyboard navigation, and a local timeline.

## Quick start

```sh
curl -fsSL https://raw.githubusercontent.com/tjmisko/switchboard/main/install.sh | sh
```

The same command works on Linux and macOS. It installs the latest release under
`~/.local` (see `INSTALL.md`), starts the daemon (a systemd user service on
Linux, LaunchAgents on macOS) and checks that the new version is running. It then
asks before adding hooks to each agent config it finds. Without a terminal to
ask on, it changes nothing and prints the commands. `sh -s -- --yes` or
`--no-hooks` answers for you. Set `SWITCHBOARD_VERSION` for another release.

From source, in a checkout, on either platform: `scripts/install --restart`.

`scripts/fleet` builds and installs one revision (default `origin/main`) on
this machine and every host in the federation hosts file, over ssh. Each host
needs a checkout at `~/Projects/switchboard`. `--status` shows what each runs.

| Platform | Release | Desktop |
|---|---|---|
| Linux x86_64 and aarch64, glibc 2.17+ | yes | Hyprland, sway / i3, X11 |
| macOS 11+, Apple silicon and Intel | yes, unsigned | WezTerm, Terminal.app |

The macOS builds are unsigned and not notarized. `install.sh` downloads with
curl, which does not quarantine them. For a tarball downloaded in a browser,
run `xattr -d com.apple.quarantine switchboard-*-apple-darwin.tar.gz` before
extracting it.

## Run

```sh
cargo build --release --bins
target/release/switchboard
```

Open `http://127.0.0.1:8788`. In another terminal:

```sh
target/release/switchboard list
target/release/switchboard next
target/release/switchboard prev
target/release/switchboard attention
target/release/switchboard focus PID:STARTTIME
target/release/switchboard mode attention
target/release/switchboard mode all
target/release/switchboard metrics
```

`list` supplies the PID and starttime. A bound session ID also works with
`focus`. Discovery alone shows unknown status. Hooks provide status evidence.

Navigation joins the controlling tty to a terminal pane and its window.
WezTerm must supply `[sbw:GUI_PID:WINDOW_ID]` in the window title.
`integrations/wezterm/switchboard.lua` supplies it. Mappings refresh every two
seconds; unavailable or stale routes return an error. Commands reply at
dispatch. Dispatch runs off the command loop, in command order, and the
compositor event confirms focus within 500 ms.

Current Hyprland uses Lua dispatch; older builds use the legacy fallback. See
the [Hyprland CLI documentation](https://wiki.hypr.land/configuring/core/advanced-configuration/using-hyprctl/).

## macOS

WezTerm and Terminal.app; no window manager is needed. The runtime directory defaults to
`~/Library/Caches/switchboard` unless `SWITCHBOARD_RUNTIME_DIR` or
`XDG_RUNTIME_DIR` is set.

`install.sh` and `scripts/install --restart` run the daemon and the menu-bar
board under launchd. They call `scripts/install-launchd.sh`, which writes both LaunchAgents from
`examples/` with the installed binary's path and loads them; `--uninstall`
removes them. Both run through `switchboard-launch` (see Accessibility below), which
the script builds into `~/Library/Application Support/switchboard/` from
`scripts/switchboard-launch.c` when that source changes. The daemon's plist sets `PATH` so it finds Homebrew's `wezterm`,
and both load only in the Aqua session, which raising and hotkeys need:

```sh
scripts/install --restart
```

Install hooks with `scripts/install-hooks.sh claude`; the hooks point at
`~/.local/bin/switchboard-hook`. For WezTerm, run
`scripts/install-hooks.sh wezterm` and add the Lua it prints to `wezterm.lua`.
Open `http://127.0.0.1:8788` for the dashboard. `switchboard watch` is the terminal
UI.

Navigation raises the exact window when the daemon has the Accessibility
grant. WezTerm's window titles end in a marker `[sbw:GUI:WINDOW]` (see
`integrations/wezterm/switchboard.lua`); switchboard reads each GUI's windows through the
Accessibility API, joins panes to them by that marker, and focus runs
`wezterm cli activate-pane`, activates the app, and raises and mains the
window (restoring it if minimized). Accessibility lists only the current
Space's windows, so windows on other Spaces (desktops) are read from the app's
Window menu, and focus reaches them by activating the app and pressing that
menu entry, which switches to the window's Space. The front-most window is read
back every 100 ms for a second after a focus and every 500 ms otherwise. A GUI
without a socket in `~/.local/share/wezterm` is not navigable.

A focus counts as verified only when the target app is front-most and every
pane on the route has the keyboard in its terminal (WezTerm's
`list-clients` `focused_pane_id`, Terminal.app's selected tab of its front
window), checked for 1.5 s after the dispatch; otherwise `metrics` counts a
failure.

Terminal.app has no CLI, so switchboard drives it over AppleScript, keyed by each
tab's tty: one listing per route refresh, and a focus that selects the tab,
activates Terminal and brings the tab's window to the front, switching Spaces.
The first listing asks for the Automation grant ("switchboard-launch wants to
control Terminal"); a denial makes switchboard leave Terminal alone and ask again a
minute later. switchboard never launches Terminal.

Grant it in System Settings > Privacy & Security > Accessibility (named Device
Control and Data Access on macOS 27). The daemon asks once at start and logs
which binary to add:

- Started by launchd, the grant belongs to
  `~/Library/Application Support/switchboard/switchboard-launch`. macOS grants privacy
  permissions to a job's responsible process, which children inherit, and the
  launcher starts switchboard as a child. switchboard itself is rebuilt by every
  `cargo install`, which changes its ad-hoc signature and voids a grant, and
  tccd on macOS 27 rejects a self-signed certificate requirement even when the
  certificate is trusted. The launcher is rebuilt only when its source changes.
- Started from a terminal that holds the grant (WezTerm does), the daemon
  inherits it and needs no entry of its own.

Without the grant navigation is weaker: each WezTerm GUI is one app-level
window (`pid:PID`), focus raises the app, and confirmation only proves the
app is in front, not which of its windows. Windows with no marker, or that
Accessibility does not list (another Space), are handled the same way.
`activate-pane` cannot make another mux window of the same GUI key. For those
app-level routes, when a GUI has several windows, focus also writes an
`SWITCHBOARD_FOCUS` user variable to the pane's tty. Load `integrations/wezterm/switchboard.lua`
(see `install-hooks.sh wezterm`) and it calls `window:focus()` (WezTerm
20230712 or later) for panes whose value carries the secret in `focus-token`
(mode 0600, in the runtime directory); other output cannot steal focus. It is a
fallback and is skipped when the window was raised through Accessibility.
Pane focus inside a GUI comes from `wezterm cli list-clients`.

`switchboard.setup` takes `focus_token_file` to override where the secret is read;
the default follows `SWITCHBOARD_RUNTIME_DIR`, then `XDG_RUNTIME_DIR/switchboard`, then
`~/Library/Caches/switchboard`. A WezTerm launched from the Dock does not see a
`SWITCHBOARD_RUNTIME_DIR` you set in a shell or launchd plist for the daemon, so set
`focus_token_file` there too. A missing file is logged as a warning.

### Hotkeys

macOS has no compositor to bind keys, so `switchboard keys` registers them itself
and sends each press to the daemon, as `switchboard next` would. It needs no
Accessibility or Input Monitoring permission. `scripts/install-launchd.sh`
runs `switchboard ui` as `com.switchboard.ui` beside the daemon; it registers the same
hotkeys and shows the board, and replaces the old `com.switchboard.keys` agent, which the
installer removes. `switchboard keys` still runs the hotkeys alone, by hand.

Bindings come from `$SWITCHBOARD_KEYS`, else `$XDG_CONFIG_HOME/switchboard/keys`, else
`~/.config/switchboard/keys`. One per line, `MODS+KEY COMMAND...`; `#` starts a
comment. Without the file the defaults apply:

```
ctrl+alt+right next
ctrl+alt+left  prev
ctrl+alt+a     attention
```

Modifiers are `cmd`, `ctrl`, `alt` (or `opt`, `option`), and `shift`, and at
least one is required. Keys are `a`-`z`, `0`-`9`, `left right up down`,
`f1`-`f20`, `space`, `return` (or `enter`), `tab`, `escape`, and
``- = [ ] ; ' , . / \ ` `` on an ANSI layout. Names ignore case. A bad line or a
repeated combination stops startup with an error naming the line. A combination
another app already owns is logged and skipped; `switchboard keys` exits nonzero only
when none register. A command goes straight to the daemon's command socket, so
only daemon commands work (`next`, `prev`, `attention`, `focus`, `mode`);
CLI-only ones such as `bar` fail at press time and are logged. If the daemon
runs with `SWITCHBOARD_RUNTIME_DIR`, set the same value in the ui plist. Presses
made while the daemon is busy are dropped rather than replayed later.

The defaults avoid `cmd`, which is what a compositor's `SUPER` maps to: Cmd+A
is Select All and browsers use Cmd+Alt+Arrow to switch tabs. Hotkeys do not
fire while Secure Keyboard Entry is active, such as in a password field or a
terminal with secure input enabled.

## Hooks and consumers

Put both release binaries on `PATH`. Merge the entries from
`examples/claude-hooks.json` into Claude's existing hook configuration. Do not
replace the entire configuration. The emitter drains stdin, sends only selected
metadata, exits silently, and tolerates a missing daemon.

Permission clears require a matching writer and call ID. When a provider omits
the call ID, attention remains until that writer's stop or a positive child end.
A sibling completion cannot clear it.

`examples/hyprland.lua`, `examples/waybar.json`, `examples/switchboard.service`,
and `examples/hypridle.conf` are optional integration examples. They are not installed automatically.
`switchboard bar` reads the published file directly. It does not enter the command
queue. Other consumers can read `live.json`; watch its directory and reopen it
after replacement.

`switchboard explain PID` prints the evidence that decided a session's status, how
long ago it opened, and the open evidence that agreed or lost.
`switchboard explain --tasks PID` lists the session's tasks, each with its role and
the signal that decided it.

`switchboard activity idle|active` records the operator's idle and active edges. The
timeline returns them as `activity` spans. An active hold past two hours is
treated as unknown, and so is the time before the first edge.

## Operator attention

The `attention` Cargo feature is off by default; a default build has none of its
code or dependencies. It records which window you focus and when you give input,
so a context switch is a real change of task rather than a focus flicker. Linux
only, except the reader messages. Build it with:

```sh
scripts/install --features attention --restart
```

`SWITCHBOARD_FEATURES` does the same. `scripts/install --status` prints the
features of the running release. `scripts/fleet` reads a per-host map from
`~/.config/switchboard/fleet-features` (`SWITCHBOARD_FLEET_FEATURES`), one
`HOST FEATURES` line per host; `local` names this machine. A host not listed gets
the default build.

What it adds:

- Input idle and active edges at 5 s, from Wayland `ext-idle-notify` (Linux). An
  idle edge is backdated by 5 s. With no input edges nobody is assumed away.
- The focused window's app id, and for a terminal its project, from the
  foreground process's cwd. Terminal classes default to `foot`,
  `org.wezfurlong.wezterm`, `kitty` and `Alacritty`; `SWITCHBOARD_TERMINAL_CLASSES`
  replaces them.
- Reader windows tied to the session they show.
- The operator state machine in `src/model/operator.rs`, which counts switches
  and recovery. Its rows are stored in `operator_contexts`, `operator_switches`,
  `operator_recovery` and `operator_away`, each stamped with the rule version, and
  `/api/timeline` returns them under an `operator` key. After a rule change,
  `switchboard rebuild operator --since YYYY-MM-DD` replays the raw edges and
  replaces rows from an older rule.

### Readers

A reader is a window that shows an agent's response, such as limpid. limpid does
not know switchboard: it sends its own binary lifecycle datagrams, described in
limpid's `EVENTS.md`, to every socket in its `[events] sockets` list. Add
`providers.sock` there. Switchboard keeps a limpid adapter, as it does for Claude and
Codex hooks; datagrams that start with `LMPD` go to it, and JSON datagrams are
provider sessions.

The adapter tracks each limpid window: its page, title and the session named in the
page's `.meta.json`. A window counts as reading only while it is focused and its page
names a session; other pages give no attention credit. Closing or blurring that
window, `exit`, the process dying, or three missed 60 s heartbeats ends the reading.

On Linux the kernel's socket credentials must match the pid in the header, or the
datagram is dropped. On macOS the header pid is used.

A reader attached to session S counts as attention to S. To list silent readers
too, add a line to the config file:

```
reader limpid limpid limpid    # name, process comm, window class
```

`live.json` targets carry a `readers` array, one entry per window (`pid`, `window`,
`name`, `resource`, `title`, `since`, `focused`), and the file has a top-level
`unattached_readers`. `/api/timeline` returns reading spans under `readers`. `scripts/waybar-actions.py picker` lists each
agent with its readers under it. `switchboard focus-reader PID` focuses a reader
window.

### What switchboard records about you

| Recorded | Not recorded |
|---|---|
| Focused window's app id (e.g. `org.mozilla.firefox`) | Window titles, URLs, document names |
| Project path of a focused terminal, from its foreground process's cwd | Command lines, file names, buffer contents |
| Agent or reader-attached session of the focused window | Anything else about non-agent processes |
| Page path and title of a focused reader window that names a session | |
| Input idle and active edges, at 5 s granularity | Key codes, key counts, mouse positions, clicks |

Keyboard input goes to the focused window, so focus with input tells which window
got it, to within 5 s, without reading a key. The edges go to
`window_edges`, `input_edges` and `reader_edges` in `history.sqlite`; the 14-day
event cleanup does not touch them. Window context is not federated.

The Codex observer connects to the app-server control socket,
`$CODEX_HOME/app-server-control/app-server-control.sock` (`~/.codex` by
default). With `SWITCHBOARD_CODEX` set it runs that binary's `app-server proxy`
instead. It only sends `initialize`, `initialized`, `thread/turns/list`,
`thread/read`, `thread/loaded/list`, and `mcpServerStatus/list`. It
reads turn end, turn failure, usage-limit, and token-usage evidence for bound
Codex sessions, and reconnects with backoff. It never starts the daemon.

Claude artifact scans supply child identity and token usage. Hooks supply
attention. Scans run on binding changes, rescan hooks, and a 20-second check.
Usage replaces the previous report for the same session and message, including
after resume. Unreported cost stays null.

## Federation

The hosts file lists one host name per line: `~/.config/switchboard/hosts`, or
the path in `SWITCHBOARD_HOSTS`. For each host the hub runs
`ssh HOST ~/.local/bin/switchboard stream` with a key made for that host only.

Set up each host NAME by hand. The key can run only `switchboard stream` on the
host, so the hub never holds a shell login there.

1. On the hub, make the key:

   ```
   ssh-keygen -t ed25519 -f ~/.ssh/switchboard_NAME -N ''
   ```

2. Allow the key on the host, restricted to the stream. This appends one line to
   the host's `~/.ssh/authorized_keys` over your normal login:

   ```
   echo "restrict,command=\"~/.local/bin/switchboard stream\" $(cat ~/.ssh/switchboard_NAME.pub)" | ssh NAME 'cat >> ~/.ssh/authorized_keys'
   ```

   The line reads `restrict,command="~/.local/bin/switchboard stream" ssh-ed25519 AAAA...`.
   To limit the key to the hub's address, add `,from="HUB_ADDRESS"` after the
   command, with the real address in place of `HUB_ADDRESS`.

The host must already be in `~/.ssh/known_hosts`; ssh runs in BatchMode and
will not ask. Without the key file the host stays down, and a key added later
is picked up without a restart.

Check that the key gets the stream and not a shell:
`ssh -o IdentitiesOnly=yes -i ~/.ssh/switchboard_NAME NAME id` prints stream
lines, not `id` output.

The hub refuses a stream that was not started by the forced command, and the
host stays down. A fallback `IdentityFile` in `~/.ssh/config` would otherwise
log in with a different key and get a full shell without any sign of it.

`scripts/fleet` and `switchboard attach` keep using your normal ssh key.

## Paths and configuration

| Variable | Default |
|---|---|
| `SWITCHBOARD_RUNTIME_DIR` | `$XDG_RUNTIME_DIR/switchboard` |
| `SWITCHBOARD_STATE_DIR` | `$XDG_STATE_HOME/switchboard`, or `~/.local/state/switchboard` |
| `SWITCHBOARD_LISTEN` | `127.0.0.1:8788`; `off` disables HTTP |
| `SWITCHBOARD_RECORD` | `dashboard`; `history` or `nothing` keep less |
| `SWITCHBOARD_SUMMARIZE` | unset; the command that writes session summaries, `off` for none |
| `SWITCHBOARD_CONFIG` | `$XDG_CONFIG_HOME/switchboard/config`, or `~/.config/switchboard/config` |
| `SWITCHBOARD_WAYBAR_HIDDEN_FLAG` | unset; a file whose presence hides the bar |
| `SWITCHBOARD_WAYBAR_COMBINED` | unset; `1` selects the combined Waybar profile |
| `SWITCHBOARD_KITTY_SOCKET` | unset; a kitty socket path with `{pid}` |
| `SWITCHBOARD_CLAUDE_PROJECTS` | `~/.claude/projects` |
| `SWITCHBOARD_PROJECTS` | `$XDG_CONFIG_HOME/switchboard/projects.json`, or `~/.config/switchboard/projects.json` |

The `config` file holds two settings, one per line, `#` starts a comment:

```
record dashboard    # nothing | history | dashboard
listen 127.0.0.1:8788
```

`record` is what the daemon keeps beyond the live board. `nothing` keeps no
history and starts from an empty board; `history` keeps the SQLite history;
`dashboard` also serves it over HTTP on the `listen` address. With no file the
value is `dashboard`. `SWITCHBOARD_RECORD` and `SWITCHBOARD_LISTEN` win over the file.
`switchboard config record history` rewrites the line; restart the daemon after.

### Session summaries

Off by default. A `summarize` line in the config file names a command, and the
daemon runs it once for each Claude or Codex session that ends:

```
summarize claude -p --model haiku
```

The rest of the line is passed to `sh -c`, and a `#` starts a comment as on any
other line. `SWITCHBOARD_SUMMARIZE` wins over the file. Restart the daemon after
changing either.

The command gets a prompt on stdin: short instructions, then the session's user
and assistant prose. Tool calls, tool output, thinking and subagent turns are
left out, each message is cut at 2,000 characters, and the middle of a session
over 48 KiB is dropped. It should print one JSON object,
`{"name", "description", "tasks", "summary"}`; any other text is kept as the
description and summary. So the command can be a model CLI or a script of your
own. It also sees `SWITCHBOARD_SESSION_ID`, `SWITCHBOARD_TRANSCRIPT` (the
transcript file), `SWITCHBOARD_HARNESS`, and `SWITCHBOARD_SUMMARY=1`.
`switchboard-hook` does nothing when `SWITCHBOARD_SUMMARY` is set, so an agent
the command starts is not tracked or summarized in turn.

Whatever the command does with the prompt is up to it: a model CLI sends the
session text to that model's provider, at that provider's price per session.

One command runs at a time, in `STATE/summaries`, and is killed with its children
after 120 seconds. A session with no user prose, or under 200 bytes of it, is
skipped, and so is one whose record is newer than its transcript. Records are
`STATE/summaries/SESSION.json`, mode 0600. `/api/summaries` serves them and the
dashboard shows them on a session's hover and pinned card.
`switchboard summarize SESSION` runs the command for one session now. Sessions
that end while the daemon is stopped are not summarized until then.

Cargo features `history` and `dashboard` (both on by default) leave the SQLite
code and the HTTP server out of the build. `scripts/check-features` checks each
combination.

`projects.json` maps an absolute directory to a short and a full project name.
The longest matching directory wins, and either name may be left out:
`{"/home/me/Projects/switchboard": {"short": "sb", "full": "switchboard daemon"}}`.
The short name is read when a session is discovered. The full name is read when
the bar renders.

The runtime directory contains `commands.sock`, `hooks.sock`, `providers.sock`,
`live.json`, and the daemon lock. Runtime and state directories are private.
Only one daemon can own a runtime or state directory. HTTP accepts loopback
addresses only.

The single store owner applies each batch, then hands its records to a history
thread that writes them to SQLite. Each batch contains at most 64 records. A
failed write is retried with backoff.

Events live in `STATE/history.sqlite`. Restart replays the events of sessions
that were still running and reconciles process lifetimes using boot ID, PID,
and starttime. Unreadable rows are skipped. Events of ended sessions are
deleted after 14 days. SIGINT and SIGTERM stop the sources and drain accepted
records.

The replaceable live feed is separate from the journal. It publishes after
changed batches, with no publication timer. Encoding and file replacement run
outside the store. Navigation and publication receive independent latest values.

HTTP answers only requests whose `Host` is a loopback name, so a page on another
site cannot read it through a rebound DNS name.

`GET /api/timeline?day=YYYY-MM-DD` clips maintained status spans to a local day.
Times are millisecond offsets from `t0`; null durations remain open. Responses
support gzip and ETags. `/api/live` returns the compact live view.

`switchboard query` and `/api/query/` answer questions about a session from the
history store; the contract is in `QUERY.md`.

## Layout

One daemon, CLI and dashboard run on both OSes; the platform work sits at the
edges, and the layers depend downward only.

- `src/sys/` is the OS boundary: processes, exits and runtime paths on both,
  and on macOS the desktop (front-most app, activation, Accessibility, hotkeys).
  Each OS answers the whole API, so no other module carries a `#[cfg]` for a
  process or desktop fact.
- `wm/` models windows: Hyprland, i3 and Sway, and X11 on Linux; on macOS the
  WezTerm GUIs and Terminal.app as `Wm::MacOS`. `terminal.rs` models panes, with
  one adapter per terminal (`apple_terminal.rs`, `herdr.rs`). `nav/` joins
  windows and panes into routes and dispatches focus.
- The bars are the platform front ends. `waybar.rs` holds the shared
  presentation and, on Linux, the publisher; `board/` renders the macOS menu-bar
  board from the same rows and `board/macos.rs` puts it on screen. `keys.rs`
  parses hotkey bindings and `sys` registers them.
- Everything else is the shared core: events in (`collector.rs`, `hook.rs`,
  `provider.rs`), state and history (`model/`, `history/`), and the live view
  and timeline out (`view.rs`, `feed.rs`, `web.rs`).

## Validation

```sh
cargo test
cargo clippy --all-targets -- -D warnings
python3 scripts/smoke.py
python3 scripts/verify-focus.py
```

`scripts/check-linux` and `scripts/check-macos` type-check and lint for the other
OS from any host; `scripts/check-features` checks each Cargo feature set.
`scripts/release-check` runs all of it and the smoke tests; run it on a Linux
machine and on a Mac before any tag.

Build debug binaries before `smoke.py`, and release binaries before
`verify-focus.py`. The smoke test uses a temporary pseudo-terminal, runtime,
state directory, and HTTP port. The focus test uses the running desktop,
temporarily changes focus, and restores the previous pane and window. It reports
client-to-verification, receipt-to-dispatch, and receipt-to-verification
percentiles separately.

`VALIDATION.md` records the desktop measurements and the remaining latency gap.

## MVP limits

Claude is the first complete hook/artifact path. Codex and Pi processes can be
discovered and navigated; Codex is also read by the app-server observer, and Pi
by `integrations/pi/switchboard.ts`. Codex hooks can use the same emitter vocabulary,
but shared app-server attribution still depends on an existing session binding.

The dashboard is the existing dashboard's frontend. Its quota readers remain
planned work. Quiet live roots and observed approvals never expire merely for
being quiet.

Status projections are maintained per agent. Updates currently reproject that
agent's spans; incremental updates to settled regions remain follow-up work.

Inferred child activity expires after two minutes without artifact activity,
except that a child with an open tool call stays live for up to 30 minutes.
Unobserved attention placeholders have the same cap. Flat children are limited
to 128 per session; live publication contains at most 256 roots and reports an
`omitted` count. Text fields are bounded. Artifact files over 64 MiB are skipped;
changed files are read again, without persisted cursors. These limits keep the
first implementation bounded and can be revised after measurement.

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. The web icons are from
Bootstrap Icons; see [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES).
