# Waybar

The circles renderer is a native Waybar module. Its source, stylesheet, ABI
header, and functional test are in `waybar/circles/`. Build and test it with:

```sh
python3 scripts/build-waybar-circles.py
```

One Rust consumer owns publication:

```sh
target/release/switchboard waybar serve
```

It watches the live-feed directory with inotify, reopens atomic replacements,
and keeps a two-second recovery check. It publishes `display.json`,
`waybar-circles.ini`, and ten `slot-N.json` files in the switchboard runtime directory.
The store and navigation do not wait for this process. Focus changes reach the
feed through an independent latest-value channel.

Circles and chips share CSS classes, order, tooltips, focus highlight, click
navigation, scroll navigation, picker, and abbreviation editor.
The first class is the tone: `working`, `idle`, `permission` or `unknown`. A status
that differs from its tone follows as a second class, such as `working waiting` or
`idle scheduled`.
Selectors include boot identity, PID, and starttime. Project abbreviations come
from `projects.json` in the config directory (`switchboard names path` prints it). Labels fit a shared width budget;
`SWITCHBOARD_WAYBAR_WIDTH` overrides its conservative 1,400-pixel default.

Personal setup comes from the environment of `switchboard waybar serve` and the daemon:

- `SWITCHBOARD_WAYBAR_HIDDEN_FLAG`: a file path. While the file exists the bar counts as hidden. Unset means always visible.
- `SWITCHBOARD_WAYBAR_COMBINED=1`: the combined Waybar profile instead of the standalone bottom bar.
- `SWITCHBOARD_KITTY_SOCKET`: a kitty socket path with `{pid}` for the kitty process, tried besides the socket in its `KITTY_LISTEN_ON`. Unset means only that one.

```sh
target/release/switchboard display status
target/release/switchboard display mode circles
target/release/switchboard display mode chips
target/release/switchboard display mode toggle
```

Without a mode file the mode is `chips`. The
publisher supports the combined Waybar profile and the standalone bottom bar.
It validates the Waybar PID generation before sending slot signals. The native
module watches the publisher's pidfd so an abruptly stopped publisher cannot
leave stale circles. Daemon death clears the published sessions.

The active services are `switchboard.service` and `switchboard-waybar.service`.

Harness coverage is that of the daemon. A session without status evidence
is unknown; the display does not manufacture idle or working state.

## Without the native module

`examples/waybar.jsonc` and `examples/waybar.css` draw the circles with ten
`custom` modules, one per slot. Each runs
`switchboard bar --follow --format waybar --slot N`, so neither the C module nor
`switchboard waybar serve` is needed. A click focuses the session in that slot
and needs `jq`. Remove the `format` lines for chips.

- Waybar has no vertical centring for a label, so the CSS margin sets the circle's
  height: (bar height - 24px) / 2.
- The config chooses circles or chips; `display mode` and
  `SWITCHBOARD_WAYBAR_HIDDEN_FLAG` have no effect.
- At most ten sessions show.
- A tooltip's age updates only when `live.json` changes.

## Validation

```sh
cargo test --test waybar --test nav
python3 scripts/waybar-smoke.py
```

The smoke test disables graphical launches and checks file replacement wakeups,
mode changes, generation-scoped selectors, exclusive publisher ownership,
daemon death, recovery, and shutdown. Run the process-signal test outside the
Codex sandbox. The native C test uses GTK test doubles and real file/pidfd events.
