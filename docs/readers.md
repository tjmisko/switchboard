# Readers

A reader is a window that shows an agent's response, such as
[limpid](https://github.com/tjmisko/limpid). Any tool can be one: it sends the
binary datagrams below to `events.sock` in the runtime directory
(`$XDG_RUNTIME_DIR/switchboard`, or `$SWITCHBOARD_RUNTIME_DIR`). The sender gets
no reply. Switchboard reads them only when built with the `attention` feature
(see [attention.md](attention.md)); a default build ignores them.

## Datagram

One datagram is one message, at most 2048 bytes: a 24-byte header, then a body
for `show` only. Integers are little-endian.

| Offset | Size | Field | Value |
|---|---|---|---|
| 0 | 4 | magic | ASCII `SBRD` |
| 4 | 1 | version | `1` |
| 5 | 1 | kind | see Kinds |
| 6 | 2 | flags | reserved: send zero, ignored on receipt |
| 8 | 4 | pid | u32, the sender's process id, 1 to 2147483647 |
| 12 | 4 | window | u32, the sender's own id for the window; 0 only with `exit` |
| 16 | 8 | at | i64, Unix time in milliseconds |

On Linux the kernel's socket credentials must match `pid`, or the datagram is
dropped. On macOS the header pid is used. `at` is used only if within 60 s of the
daemon clock; otherwise the receive time is.

## Kinds

| Kind | Name | Meaning |
|---|---|---|
| 1 | `open` | The window exists. |
| 2 | `close` | The window is gone. |
| 3 | `focus` | The window has focus. The sender's other windows lose it. |
| 4 | `blur` | The window lost focus. |
| 5 | `show` | The window shows the page in the body. |
| 6 | `exit` | The process is leaving. All its windows are dropped. |

`focus` and `show` for an unknown window also open it.

The body of `show` is four strings in this order, each a u16 byte length followed
by that many bytes of UTF-8:

| String | Kept | Meaning |
|---|---|---|
| page | 1024 bytes | Path of the page shown. |
| title | 256 bytes | Title of the page. |
| agent | 64 bytes | `claude`, `codex`, `pi`, `opencode` or a reported `source`. May be empty. |
| session | 256 bytes | The session the page belongs to, as that agent names it. Empty for none. |

A longer string is cut at a character boundary. Every other kind has no body.

A datagram is dropped when the magic, version or kind is unknown, the header or
body is short, a string is not UTF-8, bytes follow the body, or the pid or window
is out of range. Drops are counted in `switchboard metrics` as
`report_rejected`, and the first one is logged.

## Heartbeat

Every 60 s, send `show` again for each window and `focus` for the focused one.
Any datagram counts. A reader silent for more than three heartbeats (180 s) is
dropped with all its windows. So is one whose process dies.

## Rows

Each window is a row. A window counts as reading only while it is focused and its
page names a session; other pages give no attention credit. Closing or blurring
that window, `exit`, the process dying, or the missed heartbeats end the reading.

A row is named by a `reader` line in the config file whose comm is the sender's
process name:

```
reader limpid limpid limpid    # name, process comm, window class
```

A sender with no such line is named `reader`. A configured reader that is running
but has sent nothing is listed too.
