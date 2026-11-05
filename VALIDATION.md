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

The initial 16 ms dispatch target is not met. CLI subprocesses and synchronous
verification occupy the navigation owner while later commands wait. The first
implementation preserves every accepted step. Direct IPC or a measured change
to verification/coalescing policy is follow-up performance work.

The desktop check exposed duplicate window IDs across separate WezTerm GUI
processes. Navigation now queries and activates each GUI through its own socket,
and joins the title marker using both GUI PID and window ID. Hyprland focus uses
Lua dispatch on this desktop, with a legacy fallback.

Automated coverage includes duplicate lifecycle edges, PID reuse, rotation,
parallel attention ownership, same-millisecond closure, binary round trips,
truncated-log repair, cross-day replay, child expiry, usage revisions, child
artifact parsing, window-ID collisions, and silent emitter failure.

`scripts/smoke.py` also exercises discovery, real hook subprocess delivery,
child/usage ingestion, the file feed, command client, HTTP timeline, gzip, ETag
reuse, restart recovery, process death, and exclusive daemon ownership. It uses
temporary runtime, state, artifact, and pseudo-terminal fixtures.
