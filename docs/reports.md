# Reported sessions

An outside tool can show up on the board by sending JSON datagrams to
`events.sock` in the runtime directory (`$XDG_RUNTIME_DIR/switchboard`, or
`$SWITCHBOARD_RUNTIME_DIR`). The socket is mode 0600 and takes at most 2048 bytes
per datagram. The sender gets no reply.

```json
{"v":1,"kind":"session","source":"aider","session_id":"abc","event":"RunStart",
 "cwd":"/abs/path","label":"refactor","at":1730900000000,"pid":1234,"starttime":5678}
```

Required:

- `v`: `1`.
- `source`: 1 to 32 characters of `a-z 0-9 _ -`. `claude`, `codex`, `pi` and
  `opencode` are taken.
- `session_id`: 1 to 200 characters, no control characters.
- `event`: `SessionStart`, `RunStart`, `RunEnd`, `RunInterrupted`, `RunFailed`,
  `AttentionRaise`, `AttentionClear`, `ApprovalDenied`, `SessionEnd` or
  `Heartbeat`. See `docs/hooks.md`.

Optional:

- `kind`: `session`. Any other value drops the datagram.
- `cwd`: absolute path. Anything else is dropped.
- `label`: the row title, cut to 128 characters.
- `provider` and `model`: who serves the model and which model, each cut to 128
  characters. A string or nothing; any other type drops the datagram.
- `parent`: the session id of a parent session. Read, not shown yet.
- `at`: milliseconds. Used only if within 60 s of the daemon clock.
- `pid` and `starttime`: send both or neither. Unknown fields are ignored.

Bad datagrams are dropped. They are counted in `switchboard metrics` as
`report_rejected`, and the first one is logged.

## Rows

The row is named `<source>:<session_id>` on the board and shows `source` as its
agent. A `SessionStart`, `RunStart`, `AttentionRaise` or `Heartbeat` for an
unknown session creates the row. Other events for an unknown session are
dropped, so a late `RunEnd` or `SessionEnd` cannot bring a session back. At most
64 reported rows are live at once.

Without `pid`, the row ends on `SessionEnd`, or after 30 s with nothing heard.
Send a `Heartbeat` every 10 s. After a daemon restart the row gets a fresh 30 s.

With `pid` and `starttime` (field 22 of `/proc/PID/stat`), the row dies when the
process does. This needs a live process of the same user that is not a claude,
codex, pi or opencode. A process listed in `harnesses` under the same source also gives
the row its terminal (see Custom harnesses). If the check fails, the
row has no pid and falls back to the rules above. `SessionEnd` then only closes
the session.

Rows without a terminal are not navigable. `switchboard next`, `prev`, `attention` and
`focus` skip them, and `switchboard list` shows `"navigable": false`.

## Sending

```sh
scripts/report-send aider abc RunStart "refactor"
scripts/report-send aider abc SessionEnd
```

```sh
printf '%s' "$json" | socat - "UNIX-SENDTO:$XDG_RUNTIME_DIR/switchboard/events.sock"
```

## Custom harnesses

List a tool in `~/.config/switchboard/harnesses` (or `$SWITCHBOARD_HARNESSES`) and switchboard
finds it like claude, codex, pi and opencode: by process name, on a terminal, with death,
suspend and navigation.

    # name  comm   words that mean non-interactive
    aider   aider  --message -m

`comm` is the name in `/proc/PID/comm`, at most 15 bytes. A process with any
listed word in its arguments is skipped, as is one with `app-server`,
`--daemon` or `--daemonize`. Restart the daemon after editing.

A line is `name comm [word ...]`. `name` follows the `source` rules above. A
name may have several lines, one per comm. A comm cannot be claude, codex, pi or
opencode and the first line wins when it repeats. At most 32 lines, 16 words per line
and 64 bytes per word. A bad line is skipped and logged once at startup. A
missing file means no custom harnesses. A file that cannot be read stops the daemon.
A file over 16 KiB is ignored.

Shells (sh, bash, zsh, fish, dash, ksh, tcsh, csh) are refused. An interpreter
comm like node or python3 adopts every such process, so pick a distinct
process name.

Hooks: `switchboard-hook aider RunStart < payload.json`, with
`{"session_id":"abc","cwd":"/abs"}` as the minimum payload. The session shows
as `aider:abc`, the same as from `events.sock`. The hook finds its process
by walking its ancestors for the listed comm, then by `cwd`. Any other name is
dropped without output. `switchboard-hook` reads the file on every call.

A datagram with the pid and starttime of a listed process, sent under the same
source, joins its row. Another source cannot claim it. A datagram without a pid
makes its own row, unless a hook already holds the session. The 64-row limit
counts only rows without a terminal.

Avoid a comm like `node` or `python3`. Every such process on a terminal would
join the board. Use a wrapper binary with its own name. A listed tool started
directly by another listed tool, or by claude, codex, pi or opencode, is dropped in
favour of its parent.

## Renamed in this release

This is a breaking change. The old socket is not bound and the old config file
is not read, so update senders and rename the file.

| Old | New |
|---|---|
| `providers.sock` | `events.sock` |
| `~/.config/switchboard/providers` | `~/.config/switchboard/harnesses` |
| `$SWITCHBOARD_PROVIDERS` | `$SWITCHBOARD_HARNESSES` |
| `"kind":"provider"` | `"kind":"session"`; the old value is still accepted |
| `scripts/provider-send` | `scripts/report-send` |
| metrics `provider_received`, `provider_rejected` | `report_received`, `report_rejected` |
| binding source `provider_claim` | `report_claim` |
| `docs/providers.md` | `docs/reports.md` |
