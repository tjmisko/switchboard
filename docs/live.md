# live.json

The daemon publishes the live view to `$XDG_RUNTIME_DIR/switchboard/live.json`
(`SWITCHBOARD_RUNTIME_DIR` overrides the directory). The file is replaced
atomically. Watch the directory and reopen the file after each replacement.

## Contract (v2)

Top level:

| Field | Meaning |
|---|---|
| `v` | Contract version. Always `2`. v1 consumers must be updated. |
| `version` | Counter that increases with every change. |
| `generated_at` | Milliseconds since the epoch. |
| `omitted` | Sessions left out because the list is capped at 256. |
| `capabilities` | `{"terminals": [...], "wm": "hyprland"}`. `wm` is `none` when no window manager is detected. |
| `publisher_pid`, `publisher_started`, `publisher_boot` | Identity of the daemon that wrote the file. |
| `targets` | Sessions, in navigation order. |

Each target:

| Field | Meaning |
|---|---|
| `pid`, `starttime`, `boot` | Process identity. Together they make the selector `boot:BOOT:pid:PID:start:STARTTIME`. Absent on a row reported over `providers.sock` without a process. |
| `serial` | Only on a row reported over `providers.sock` without a process: the daemon's number for it. The row has no `pid`, `starttime` or `boot`, and is not navigable. |
| `tty` | Controlling tty number. `0` when the row has no terminal. |
| `title`, `project`, `session`, `cwd`, `agent` | Names. `session` and `cwd` may be null. |
| `status` | Code: 0 unknown, 1 working, 2 idle, 3 permission, 4 delegating, 5 suspended, 6 limited (usage limit reached), 7 waiting (between turns, background work running), 8 scheduled (between turns, only a timer pending). The daemon does not write 5 here: a stopped session keeps the status it had and sets `suspended`. Readers still accept 5. |
| `status_name` | The name for `status`. Prefer this. |
| `suspended` | True while the process is stopped by job control (Ctrl-Z). |
| `status_since`, `observed_at` | Milliseconds since the epoch. |
| `children` | Count of child agents with an open activity or attention span. |
| `children_seen` | Count of distinct child agents seen in this session. |
| `navigable` | True when the row has a terminal location, so `next`, `prev`, `attention` and `focus` can reach it. On a remote row, see below. |
| `workspace` | Workspace number. Null when unknown, negative for special workspaces. |
| `focused` | True for the session whose pane is focused. |

## Remote rows

`~/.config/switchboard/hosts` (`SWITCHBOARD_HOSTS` overrides) lists one `ssh_config` alias
per line. The daemon runs `ssh -T -o BatchMode=yes HOST switchboard stream` for each
and merges the rows it reads into `targets`. `switchboard` must be on the remote
non-interactive `PATH`.

A remote row has the same fields as a local one, plus:

| Field | Meaning |
|---|---|
| `remote` | Always `true`. |
| `host` | The alias from the hosts file. |
| `selector` | `host:HOST:boot:BOOT:pid:PID:start:STARTTIME`. Use it with `switchboard focus`. |
| `stale` | True when the host's stream dropped or went quiet. |
| `navigable` | True when the row is bound to a local WezTerm pane that is still listed. |
| `reattach` | True when the agent runs inside tmux on the host, so `focus` can reattach it. |

`tty` is `0` and `workspace` is the bound pane's workspace, or null. Rows from a
host that stays stale for 5 minutes are dropped. `switchboard stream` never forwards
remote rows.

A remote session inside tmux is announced through tmux passthrough. The remote
tmux needs `set -g allow-passthrough all` (tmux 3.3 or later; `on` only passes
it while the pane is visible); switchboard does not set it. The agent must still have
`SSH_CONNECTION` or `SSH_CLIENT`, which it gets only in a pane created after the
session was created or last attached over ssh. Nested tmux is not supported.

### Reattaching

`focus` on a remote row that has no local pane but has `reattach` opens a terminal and
runs `switchboard attach SELECTOR` in it. That binds the new pane to the row, then runs
`ssh -t HOST ~/.local/bin/switchboard attach TAIL`, which attaches tmux to the agent's
pane on the host. A client already attached stays attached. If the session has ended,
the window says so and waits for Enter. A stale host is refused without a window.

The terminal is the `terminal` line in the config file, a command prefix that the
program and its arguments are appended to. The default is
`wezterm cli spawn --new-window --`, which needs a running WezTerm.

```
terminal wezterm start --
```

## Commands

```sh
switchboard bar              # Waybar JSON
switchboard bar polybar      # one Polybar line
switchboard watch            # live view in any terminal, also over SSH
switchboard pick             # token, label, workspace, cwd; tab separated
```

`switchboard pick | fzf -d '\t' --with-nth=2,3,4 | cut -f1 | xargs switchboard focus`

For rofi, use `switchboard pick | rofi -dmenu -i -display-columns 2,3,4 -format i`
and map the index back to the line.

## Polybar

See `examples/polybar.ini`. The module runs `switchboard bar polybar` once a second.
Each cell is clickable and focuses its session.

## eww

```
(deflisten agents :initial "[]"
  "while true; do jq -c '[.targets[] | {project, status: .status_name, workspace, focused}]' \"$XDG_RUNTIME_DIR/switchboard/live.json\"; sleep 1; done")
```

## i3blocks

```ini
[switchboard]
command=jq -r '"\(.targets|length) agents, \([.targets[]|select(.status==3)]|length) need you"' "$XDG_RUNTIME_DIR/switchboard/live.json" 2>/dev/null || echo "switchboard down"
interval=2
```

Other one-liners:

```sh
jq -r '.targets[] | "\(.status_name)\t\(.project)"' "$XDG_RUNTIME_DIR/switchboard/live.json"
jq '.targets | map(select(.status_name == "permission")) | length' "$XDG_RUNTIME_DIR/switchboard/live.json"
```
