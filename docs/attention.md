# Operator attention

The `attention` Cargo feature is off by default; a default build has none of its
code or dependencies. It records which window you focus and when you give input,
so a context switch is a real change of task rather than a focus flicker. Linux
only, except the reader messages. Build it with:

```sh
scripts/install --features attention --restart
```

`SWITCHBOARD_FEATURES` does the same. `scripts/install --status` prints the
features of the running release.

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

## Readers

A reader is a window that shows an agent's response, such as [limpid](https://github.com/tjmisko/limpid). limpid does
not know switchboard: it sends its own binary lifecycle datagrams, described in
limpid's [`EVENTS.md`](https://github.com/tjmisko/limpid/blob/main/EVENTS.md), to every socket in its `[events] sockets` list. Add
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

## What switchboard records about you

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
