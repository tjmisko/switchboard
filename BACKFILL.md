# Backfill as a subprocess

The live loop reads whole transcripts today. `Scanner::scan` walks every
agent meta under a session's `subagents/` tree, including terminal workflow
runs, and parses each changed transcript into a vector of JSON values. That
is where the daemon's memory peak comes from, and the 128-meta cap that
bounds it silently drops the files that matter. Live status needs none of
that. The two consumers of transcript contents, usage totals (D14) and
per-agent child history, are not live.

## Rule

The live loop never reads a file from offset 0. It stats, it probes, and it
advances a byte cursor on files it already tracks, reading only new
newline-terminated bytes. Everything that reads from 0 is backfill, and
backfill runs in a subprocess the daemon spawns.

One exception: at session first sight the live loop streams the root
transcript once, keeping only the latest `ai-title` record and nothing
else, then sets the cursor to the file's length. The title is a live
concern and this is one bounded streaming pass over one file.

## Backfill subprocess

`switchboard backfill --pid <pid> --start <starttime> --boot <boot> --session
<session-id> <session-dir> [<run-dir>]`

- `session-dir` is `<proj>/<session-id>` under `~/.claude/projects`. The
  root transcript is `<session-dir>.jsonl` beside it.
- With no `run-dir`: read the root transcript, every `agent-*.jsonl` under
  `<session-dir>/subagents/` (flat), and every `agent-*.jsonl` under each
  `<session-dir>/subagents/workflows/wf_*/`.
- With `run-dir`: read only that run's `agent-*.jsonl` files.
- For each transcript, emit one `Usage` per message with the same keys the
  live scan uses today: `message` is `<id>` for the root transcript and
  `<agent-id>:<id>` for an agent, `Usage.at` is the transcript timestamp,
  `Event.at` is now. Reuse the existing `usage`, `lines` and `epoch` helpers
  in `src/scan.rs` by moving them to a shared place; do not duplicate them.
- For each agent transcript, emit one `ChildObserved` with `id` =
  agent id, `label` = `agentType` from the meta, `start` and
  `last_activity` from the transcript timestamps, and `end =
  Some(last_activity)`. Backfill only ever describes finished work, so every
  child it reports is closed.
- Send each event as a wire-encoded datagram to `config::hooks_socket()`
  with a blocking `UnixDatagram` so the kernel applies backpressure. Sleep
  10 ms after every 64 sends. The collector awaits the inbound queue for
  Usage and ChildObserved instead of dropping on overflow, so backpressure
  reaches the subprocess; Hook and Activity keep the non-blocking path. A
  send error exits non-zero, and the supervisor writes no marker then.
- Stream each file line by line; never hold a whole transcript in memory.
  Keep the existing per-line and per-file size bounds.
- Exit 0 when done. Print nothing on success.

Extend `collector::run` to accept `EventKind::ChildObserved` from the
socket. `wire` already encodes it.

## Daemon side

Add `src/backfill.rs` with the subprocess entry point and a supervisor task
spawned from `spawn_sources` in `src/main.rs`. The supervisor receives
`BackfillRequest { key: ProcessKey, session: String, dir: PathBuf, run:
Option<PathBuf> }` on an mpsc channel and runs one `tokio::process::Command`
at a time, `nice -n 10`, using `std::env::current_exe()`. Stderr goes to
the daemon's stderr. A failed exit is logged and not retried.

Two triggers, both from `scan::run`, which already holds the roots and the
probe state:

1. **Session first sight.** When the live loop first tracks a Claude root
   with a session id, request a full backfill for it, unless the marker says
   it is done (below).
2. **Run reached terminal.** When `Scanner::workflows` emits a run's final
   observation (snapshot became current), request a backfill for that run
   dir. A run that started after the session's first-sight backfill is only
   read here, once, when it is finished.

Marker: `config::runtime_dir()/backfill/<session-id>` holds the millisecond
time the full backfill started, written by the supervisor on exit 0. On
first sight, skip the full backfill if the marker exists and the root
transcript's mtime and the session dir's mtime are both at or before it.
Per-run requests write no marker; a redundant run backfill is cheap and
idempotent.

Order of operations on first sight: the live loop snapshots its cursors at
the current end of each tracked file first, then requests backfill. Overlap
between the two readers is harmless because usage upserts are keyed; a gap
is impossible because the cursor snapshot precedes the backfill start.

## Live loop after the change

`Scanner::scan` keeps: resolving the project dir, session names, codex
names, and the flat `subagents/` children (Agent-tool subagents, bounded by
one readdir, with their existing end detection). It drops the walk into
`subagents/workflows/` entirely. The probe reports live runs as children;
backfill reports their agents when the run finishes.

Replace the stamp-and-reread with a cursor: `HashMap<(ProcessKey,
PathBuf), u64>`. Tracked files are the root transcript, the flat agent
transcripts, and the agent transcripts under runs the probe currently holds
in `runs`. On each pass read only complete lines after the cursor. A file
shorter than its cursor restarts from 0 (truncation or `/clear`). A file
first seen while its run is already live starts at 0: it was created after
backfill and is small. A file first seen at session first sight starts at
its current length.

`stamps` stays only for the small files it still guards (meta files,
session name records). The 128-meta counter goes away.

## Children as a working set

In `Spans::expire`, remove a child from `children` once its activity span
has been closed for longer than the window. The activity spans keep the
history. The eviction in `Spans::observe` stays as a guard. `live.rs`'s
`children` count then means children active within the window.

## Out of scope

- Dashboard rendering of per-agent history.
- Codex and Pi backfill.
- Any change to the probe's liveness rules.
- Editing existing comments or docs. Do not edit CLAUDE.md, WORKFLOWS.md,
  or this file.

## Tests

`tests/backfill.rs` and additions to `tests/scan.rs` and `tests/workflows.rs`,
temp dirs under `std::env::temp_dir()`, names "should … when …".

1. should emit keyed usage for the root transcript, flat agents and workflow
   agents when backfilling a whole session dir.
2. should emit only that run's agents when a run dir is given.
3. should emit every backfilled child closed at its last activity.
4. should produce the same usage keys as the live scan for the same file
   (so backfill and live never double count).
5. should accept a ChildObserved datagram in the collector and reject other
   kinds it did not accept before.
6. should read only the appended lines when a tracked transcript grows.
7. should restart from 0 when a tracked transcript shrinks.
8. should start a file at its current length at session first sight and at
   0 when it appears under a live run.
9. should not walk subagents/workflows in the live scan (a session with 300
   workflow agent metas yields no ChildObserved from `scan`).
10. should request a full backfill on first sight and skip it when the
    marker is newer than the transcript and session dir.
11. should request a run backfill when the probe reports a run terminal.
12. should prune a child from the working set once its span has been closed
    past the window, and keep its activity span.
13. should pace sends (unit test on the pacing helper, not timing based).
