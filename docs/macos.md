# macOS

WezTerm and Terminal.app; no window manager is needed. The runtime directory defaults to
`~/Library/Caches/switchboard` unless `SWITCHBOARD_RUNTIME_DIR` or
`XDG_RUNTIME_DIR` is set.

`install.sh` and `scripts/install --restart` run the daemon and the menu-bar
board under launchd. They call `scripts/install-launchd.sh`, which writes both LaunchAgents from
`examples/` with the installed binary's path and loads them; `--uninstall`
removes them. Both run through `switchboard-launch` (see [Accessibility](#accessibility)), which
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

## Navigation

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

## Order

Sessions sort by desktop (Space), then window position, then tab, as they do under a
tiling window manager. Desktops are numbered from 1 across displays in Mission
Control's order. The desktop comes from the private CGS calls Mission Control uses
(`CGSCopyManagedDisplaySpaces`, `CGSCopySpacesForWindows`), which macOS does not
document; if a release changes them, sessions fall back to the order they were first
seen. A window's id is read through Accessibility while it is on the current desktop
and kept after it moves, so a WezTerm window on another desktop is placed once it has
been seen since the daemon started. Tabs follow the tab bar, so dragging a tab
re-sorts its sessions. Terminal.app sessions are not placed yet and sort after
WezTerm's.

## Terminal.app

Terminal.app has no CLI, so switchboard drives it over AppleScript, keyed by each
tab's tty: one listing per route refresh, and a focus that selects the tab,
activates Terminal and brings the tab's window to the front, switching Spaces.
The first listing asks for the Automation grant ("switchboard-launch wants to
control Terminal"); a denial makes switchboard leave Terminal alone and ask again a
minute later. switchboard never launches Terminal.

## Accessibility

Grant Accessibility in System Settings > Privacy & Security > Accessibility (named Device
Control and Data Access on macOS 27). The daemon asks once at start and logs
which binary to add:

- Started by launchd, the grant belongs to
  `~/Library/Application Support/switchboard/switchboard-launch`. macOS grants privacy
  permissions to a job's responsible process, which children inherit, and the
  launcher starts switchboard as a child. switchboard itself is rebuilt by every
  `cargo install`, which changes its ad-hoc signature and voids a grant, and
  tccd on macOS 27 rejects a self-signed certificate requirement even when the
  certificate is trusted. The launcher is replaced only when its source changes,
  even when a release ships a different build of the same source. A grant pins
  the launcher's exact build: after a replacement, System Settings still shows the
  old entry turned on, but it no longer applies. Remove it with - and add the
  launcher again.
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

## Hotkeys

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
