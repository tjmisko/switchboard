# Bars and pickers

The daemon publishes every session to `live.json` after each change. A bar is
anything that shows that file. There are three ways to get one, from most to
least built in.

## Built in

- **Waybar** (Linux): a native module with one circle or chip per session. The
  installer builds it when `waybar` is on `PATH`. See [waybar.md](waybar.md).
  A bar of Switchboard's own is planned to replace it; `switchboard bar` stays.
- **Layer surface** (Linux, Wayland): `switchboard ui`, in a build with the `bar`
  cargo feature, which is off by default. It draws the same circles and chips on
  a surface of its own at the top of the screen, or the bottom with
  `SWITCHBOARD_BOARD_ANCHOR=bottom`. A click focuses the session, a right click
  switches between circles and chips, and the wheel moves to the next or previous
  session. It needs a compositor with wlr-layer-shell, such as Hyprland or sway;
  GNOME has none. Labels are drawn one glyph per character with no text shaping,
  so ligatures, combining marks and right-to-left text come out wrong.
- **Menu bar** (macOS): `switchboard ui`, which the installer runs. See
  [macos.md](macos.md).
- **Terminal**: `switchboard watch` draws the board in any terminal, also over
  ssh.

## A command your bar runs

Any bar that can run a command on an interval can show the board.

```sh
switchboard bar              # one JSON object: text, class, tooltip
switchboard bar polybar      # one Polybar line, each cell clickable
```

`switchboard bar` prints the shape Waybar's `custom` module reads.
`examples/waybar.json` and `examples/polybar.ini` are
complete modules. Both commands read `live.json` and never wait on the daemon.

## Reading live.json yourself

For anything else, read the file. The contract is in [live.md](live.md). It is
replaced atomically, so watch the directory and reopen the file, or poll it.
These are starting points, not maintained integrations:

```sh
# sessions and their status
jq -r '.targets[] | "\(.status_name)\t\(.project)"' "$XDG_RUNTIME_DIR/switchboard/live.json"

# how many need you
jq '.targets | map(select(.status_name == "permission")) | length' "$XDG_RUNTIME_DIR/switchboard/live.json"
```

i3blocks:

```ini
[switchboard]
command=jq -r '"\(.targets|length) agents, \([.targets[]|select(.status_name=="permission")]|length) need you"' "$XDG_RUNTIME_DIR/switchboard/live.json" 2>/dev/null || echo "switchboard down"
interval=2
```

eww:

```
(deflisten agents :initial "[]"
  "while true; do jq -c '[.targets[] | {project, status: .status_name, workspace, focused}]' \"$XDG_RUNTIME_DIR/switchboard/live.json\"; sleep 1; done")
```

## Pickers

`switchboard pick` prints one line per session: token, label, workspace and cwd,
tab separated. The token goes to `switchboard focus`.

```sh
switchboard pick | fzf -d '\t' --with-nth=2,3,4 | cut -f1 | xargs switchboard focus
```

For rofi, use `switchboard pick | rofi -dmenu -i -display-columns 2,3,4 -format i`
and map the index back to the line.
