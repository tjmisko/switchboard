# Backfill as a subprocess

Live status needs little from a transcript. Usage totals and per-agent history
need all of it. Claude reports no per-session tokens, so the transcript is the
only source for usage. Reading whole transcripts in the daemon was where its
memory peak came from. So the daemon reads only what is new, and a subprocess
reads the rest.

The code is `src/backfill.rs` (subprocess and supervisor), `src/scan.rs` (the
live loop), `src/claude/scan.rs` and `src/pi/scan.rs` (the scans and the
triggers) and `src/transcript.rs` (the shared line reader).

## Rule

The live loop never reads a file from offset 0 that existed before it started
tracking the session. It stats, it probes, and it advances a byte cursor on
the files it tracks, reading only new newline-terminated lines. Everything
that reads old content is backfill, and backfill runs in a subprocess the
daemon spawns.

One exception: at session first sight the live loop streams the root
transcript once, keeps only the latest `ai-title` record, and sets the cursor
to the end of the file. The title is a live concern.

## Live loop

`Scanner::scan` keeps a cursor per tracked file. The tracked files are the root
transcript, the flat agent transcripts under `subagents/`, and the agent
transcripts of the workflow runs the probe currently holds as live.

- A file first seen at session first sight starts at its current length.
- A file first seen later starts at 0. It was created after first sight.
- A file shorter than its cursor restarts from 0 (truncation or `/clear`).

The scan emits `Usage` for new lines, `ChildObserved` for flat agents, and
`WorkerObserved` for the agents of live runs. It does not walk finished runs.

## Subprocess

`switchboard backfill --harness <harness> --pid <pid> --start <starttime> --boot <boot>
--session <session-id> <session-dir> [<run-dir>]`

- `harness` picks the reader: `claude` reads the layout below, `pi` reads one
  session file, and other harnesses emit nothing.

- `session-dir` is `<proj>/<session-id>` under `~/.claude/projects`. The root
  transcript is `<session-dir>.jsonl` beside it.
- With no `run-dir` it reads the root transcript, every `agent-*.jsonl` under
  `<session-dir>/subagents/`, and every `agent-*.jsonl` under each
  `<session-dir>/subagents/workflows/wf_*/`.
- With `run-dir` it reads only that run's agent transcripts.
- It emits one `Usage` per message with the keys the live scan uses: `<id>` for
  the root transcript and `<agent-id>:<id>` for an agent. Usage upserts are
  keyed, so backfill and the live scan never double count.
- For each flat agent it emits one `ChildObserved`, closed at its last
  activity.
- For each agent of a run it emits one `WorkerObserved`. The worker is left
  open only when the run has no snapshot, the journal has not ended it, and
  its last activity is under 30 minutes old.
- For each run it emits one `WorkflowObserved` with the run's bounds and the
  snapshot's name and status.
- Files are streamed line by line. A whole transcript is never held in memory.
- Each event is a wire-encoded datagram to the hooks socket. It sleeps 10 ms
  after every 64 sends. The collector awaits its queue for `Usage`,
  `ChildObserved`, `WorkflowObserved` and `WorkerObserved` instead of dropping
  on overflow, so backpressure reaches the subprocess. `Hook` and `Activity`
  keep the non-blocking path.
- A send error exits non-zero. Success prints nothing.

## Supervisor

`backfill::supervise` runs in the daemon. It takes `BackfillRequest`s from a
channel and runs one subprocess at a time, under `nice -n 10` when `nice` is
there, using the daemon's own executable. A run is killed after 10 minutes. A
failed run is logged and not retried.

Two triggers, both in `src/claude/scan.rs`. Pi has the first, in
`src/pi/scan.rs`:

1. **Session first sight.** When the live loop first tracks a Claude root with
   a session id, it requests a full backfill, unless the marker says it is
   done.
2. **Run reached terminal.** When the workflow probe reports the end of a run
   it had reported open, it requests a backfill for that run directory.

The marker is `<runtime dir>/backfill-workflows-v2/<session-id>`. It holds the
millisecond time the full backfill started, and the supervisor writes it on
exit 0. A full backfill is skipped when the marker exists and the root
transcript's mtime and the session directory's mtime are both at or before it.
Run requests write no marker. A repeated run backfill is cheap and idempotent.

At first sight the cursors are set before the backfill is requested. The two
readers may overlap, which is harmless because usage is keyed. They cannot
leave a gap.

## Children as a working set

`Spans::expire` removes a child from `children` once its last span has been
closed for 120 s and it has no open attention. The activity spans keep the
history. The `children` count in `live.json` is the children with an open
span; `children_seen` is every child the session has had.

## Not built

- Codex backfill.

## Tests

`tests/backfill.rs`, `tests/scan.rs` and `tests/workflows.rs`.
