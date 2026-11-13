# Waybar cutover

The existing circles renderer is retained. Its source, stylesheet, ABI header,
and functional test are copied into `waybar/circles/`. Build and test it with:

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

Both circles and chips keep the existing CSS classes, order, tooltips, focus
highlight, click navigation, scroll navigation, picker, and abbreviation editor.
Selectors include boot identity, PID, and starttime. Project abbreviations come
from the existing `switchboard/projects.json`. Labels fit a shared width budget;
`SWITCHBOARD_WAYBAR_WIDTH` overrides its conservative 1,400-pixel default.

Personal setup comes from the environment of `switchboard waybar serve` and the daemon:

- `SWITCHBOARD_WAYBAR_HIDDEN_FLAG`: a file path. While the file exists the bar counts as hidden. Unset means always visible.
- `SWITCHBOARD_WAYBAR_COMBINED=1`: the combined Waybar profile instead of the standalone bottom bar.
- `SWITCHBOARD_KITTY_SOCKET`: a kitty socket path with `{pid}` for the kitty process, tried besides the sockets it is seen listening on. Unset means only those.

```sh
target/release/switchboard display status
target/release/switchboard display mode circles
target/release/switchboard display mode chips
target/release/switchboard display mode toggle
```

The existing display mode is adopted until switchboard's mode file is written. The
publisher supports the combined Waybar profile and the standalone bottom bar.
It validates the Waybar PID generation before sending slot signals. The native
module watches the publisher's pidfd so an abruptly stopped publisher cannot
leave stale circles. Daemon death clears the published sessions.

## Prepare and apply

```sh
python3 scripts/waybar-cutover.py prepare artifacts/waybar-cutover
```

Preparation leaves active configuration untouched. Review the generated files
and `plan.json`. The plan includes original hashes and backups. Applying it
updates files under `~/dotfiles`, links the new service units, enables the
switchboard services, stops the old Waybar publishers, restarts Waybar, and reloads
Hyprland. It retains the installed native library and the Go daemon used by
other consumers. It does not change provider hook configuration.

The standing permission policy requires approval before the persistent service
operations:

```sh
python3 scripts/waybar-cutover.py apply artifacts/waybar-cutover
python3 scripts/waybar-cutover.py rollback artifacts/waybar-cutover
```

The apply operation checks for concurrent edits and restores configuration and
service state if verification fails. A later rollback also rejects concurrent
edits. The active services are `switchboard.service` and `switchboard-waybar.service`.

Provider coverage remains that of the backend. A session without status evidence
is unknown; the display does not manufacture idle or working state.

## Validation

```sh
cargo test --test waybar --test nav
python3 scripts/waybar-smoke.py
```

The smoke test disables graphical launches and checks file replacement wakeups,
mode changes, generation-scoped selectors, exclusive publisher ownership,
daemon death, recovery, and shutdown. Run the process-signal test outside the
Codex sandbox. The native C test uses GTK test doubles and real file/pidfd events.
