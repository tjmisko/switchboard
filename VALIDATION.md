# MVP validation

Measured on the running desktop on 2026-11-05. Release build, two WezTerm GUI
processes, five navigable roots. This is one small run, not a latency guarantee.

| Path, 12 sequential commands | p50 | p95 | p99 |
|---|---:|---:|---:|
| Client startup through verified pane/window | 47.6 ms | 75.7 ms | 75.7 ms |
| Command received through focus dispatch | 16.1 ms | 35.2 ms | 35.2 ms |
| Command received through verified pane/window | 45.6 ms | 74.0 ms | 74.0 ms |

No focus failures. Eight concurrent cycle commands then preserved the expected
order during a burst of 1,216 hook datagrams. Maximum observed command queue
depth was six. Receipt-to-dispatch p95 was 389.3 ms for that queued burst.

The initial 16 ms dispatch target was not met on 2026-11-05. CLI subprocesses
and synchronous verification occupied the navigation owner while later commands
waited. Hyprland now uses its request socket directly, replies at dispatch, and
confirms focus from the compositor event. Pane activation and window focus run
concurrently, and dispatch runs off the command loop in command order.

Measured on 2026-11-06 with a scratch daemon of the merged build, 12 commands
and an 8-command burst, at load average 8. Dispatch was not yet off the command
loop in this run.

| | 2026-11-05 (old path) | 2026-11-06 (merged build) |
|---|---:|---:|
| Client start to compositor focus event, p50 | 9.2 ms | 1.4 ms |
| Client start to reply, p50 | 25-75 ms | 15.6 ms |
| Received to dispatch, p50 | 14-16 ms | 14.4 ms (pane activation, concurrent) |
| Burst of 8, dispatch p95 | 389 ms | 121 ms |
| Failures / superseded / missed events | 0 | 0 / 0 / 0 |

The live bar path after cutover was not measured cleanly. The machine was at
load 43 with swap full, `wezterm cli` took up to 570 ms per call, and
`activate-pane` hit its 750 ms timeout.

The desktop check exposed duplicate window IDs across separate WezTerm GUI
processes. Navigation now queries and activates each GUI through its own socket,
and joins the title marker using both GUI PID and window ID. Hyprland focus uses
Lua dispatch on this desktop, with a legacy fallback.

Automated coverage includes duplicate lifecycle edges, PID reuse, rotation,
parallel attention ownership, same-millisecond closure, binary round trips,
journal replay after a restart, child expiry, usage revisions, child
artifact parsing, window-ID collisions, and silent emitter failure. History is
SQLite (`src/journal.rs`, `src/history/`); the append-only log and its repair
are gone.

`scripts/smoke.py` also exercises discovery, real hook subprocess delivery,
child/usage ingestion, the file feed, command client, HTTP timeline, gzip, ETag
reuse, restart recovery, process death, and exclusive daemon ownership. It uses
temporary runtime, state, artifact, and pseudo-terminal fixtures.

## macOS (2026-11-11)

WezTerm 20240203, macOS 27.2, arm64. `scripts/verify-focus-macos.py`, Finder in
front before each focus, three panes over two mux windows in one GUI:

| | min | max |
|---|---|---|
| dispatch | 62 ms | 95 ms |
| WezTerm frontmost | 53 ms | 71 ms |
| verified (metrics) | 123 ms | 158 ms |

6/6 focuses passed with 0 failures, including the pane in the second window
(`SWITCHBOARD_FOCUS` raise).
