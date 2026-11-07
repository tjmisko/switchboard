# Providers

An outside tool can show up on the board by sending JSON datagrams to
`providers.sock` in the runtime directory (`$XDG_RUNTIME_DIR/switchboard`, or
`$SWITCHBOARD_RUNTIME_DIR`). The socket is mode 0600 and takes at most 2048 bytes
per datagram. The sender gets no reply.

```json
{"v":1,"source":"aider","session_id":"abc","event":"RunStart",
 "cwd":"/abs/path","label":"refactor","at":1730900000000,"pid":1234,"starttime":5678}
```

Required:

- `v`: `1`.
- `source`: 1 to 32 characters of `a-z 0-9 _ -`. `claude`, `codex` and `pi` are
  taken.
- `session_id`: 1 to 200 characters, no control characters.
- `event`: `SessionStart`, `RunStart`, `RunEnd`, `RunFailed`, `AttentionRaise`,
  `AttentionClear`, `SessionEnd` or `Heartbeat`.

Optional:

- `cwd`: absolute path. Anything else is dropped.
- `label`: the row title, cut to 128 characters.
- `at`: milliseconds. Used only if within 60 s of the daemon clock.
- `pid` and `starttime`: send both or neither. Unknown fields are ignored.

Bad datagrams are dropped. They are counted in `switchboard metrics` as
`provider_rejected`, and the first one is logged.

## Rows

The row is named `<source>:<session_id>` on the board and shows `source` as its
agent. A `SessionStart`, `RunStart`, `AttentionRaise` or `Heartbeat` for an
unknown session creates the row. Other events for an unknown session are
dropped, so a late `RunEnd` or `SessionEnd` cannot bring a session back. At most
64 provider rows are live at once.

Without `pid`, the row ends on `SessionEnd`, or after 30 s with nothing heard.
Send a `Heartbeat` every 10 s. After a daemon restart the row gets a fresh 30 s.

With `pid` and `starttime` (field 22 of `/proc/PID/stat`), the row dies when the
process does. This needs a live process of the same user that is not a claude,
codex or pi. If the check fails, the row has no pid and falls back to the rules
above. `SessionEnd` then only closes the session.

Provider rows are not navigable. `switchboard next`, `prev`, `attention` and `focus`
skip them, and `switchboard list` shows `"navigable": false`.

## Sending

```sh
scripts/provider-send aider abc RunStart "refactor"
scripts/provider-send aider abc SessionEnd
```

```sh
printf '%s' "$json" | socat - "UNIX-SENDTO:$XDG_RUNTIME_DIR/switchboard/providers.sock"
```
