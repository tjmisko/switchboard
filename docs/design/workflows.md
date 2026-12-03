# Workflow liveness

A Claude root that launched a Workflow-tool run parks its main thread on
"Waiting for N dynamic workflow to finish". Its Stop hook fires, so switchboard
marks it idle. The workflow's agents fire no hooks. The only evidence they
are running is on disk. The root must show status 4 (delegating) while a run
is live.

## What Claude Code writes (2.1.318, observed)

Per session, under `~/.claude/projects/<proj>/<session-id>/`:

- `subagents/workflows/<run-id>/journal.jsonl` — append-only. Line types:
  `launched`, `started` (key, agentId, label, phase), `result` (key,
  agentId, result), `failed` (key, agentId; agentId may be ""). No
  timestamps. No terminal line. Unknown types must be ignored.
- `subagents/workflows/<run-id>/agent-<id>.jsonl` — one transcript per
  agent. Its mtime is the only activity heartbeat. The last line is a user
  tool_result, never an end_turn, so `stop_reason` cannot close it.
- `subagents/workflows/<run-id>/agent-<id>.meta.json` — `agentType` is
  always `workflow-subagent`; also `description` (label), `workflowPhase`,
  `model`.
- `workflows/<run-id>.json` — the snapshot. Written once, when the run
  ends. `status` is `completed`, `failed`, or `killed`. A run that crashed
  or was SIGKILLed has none.
- `workflows/scripts/<name>-<run-id>.js` — the script; the filename carries
  the workflow name.

Run ids look like `wf_d971a30e-f36`. Resuming a run (`resumeFromRunId`)
reuses the same run id and directory and does not rewrite the snapshot until
the run ends again. So a snapshot is current only if its mtime is at or after
the journal's mtime. A "killed" snapshot beside a growing journal is a live
run. Agent transcript mtimes do not enter this test: a killed run can flush
an agent transcript a second after its snapshot (seen on disk), and a resume
appends to the journal before any agent transcript moves.

There is no live registry on disk. Sessions accumulate runs: one session
had 13 runs and 2475 agent metas. The probe below does not depend on the number
of finished runs.

## Probe

Each live run is one workflow record on the root, kept apart from the root's
children. `Scanner::workflows(&mut self, base, roots, at) -> Vec<Event>` in
`src/scan.rs` does the work. For each Claude root with a session id:

1. Resolve the project dir the same way `scan` does.
2. List `<session-id>/subagents/workflows/`, at most 512 entries. For each
   `wf_*` dir:
   - stat `<session-id>/workflows/<run-id>.json` and the run's
     `journal.jsonl`.
   - If the snapshot exists and its mtime is at or after the journal mtime
     (the run dir's mtime when there is no journal), the run is terminal. Emit
     nothing unless this scanner had reported the run as open. Then emit one
     final observation with `end = Some(snapshot mtime)` and the snapshot's
     `status`, and request a backfill of the run dir (see `backfill.md`).
     Terminal runs never get a readdir.
   - Otherwise readdir the run dir and take the max mtime over `journal.jsonl`
     and every `agent-*.jsonl`. That is the real activity time.
   - `start` is the journal's mtime the first time the run is seen, kept
     after that. It falls back to the run dir's mtime.
   - A run with no snapshot whose activity is more than 30 minutes old and
     that this scanner never reported open is dead (crash, SIGKILL, daemon
     started long after). Emit nothing and remember its journal and run dir
     mtimes; skip its readdir until one of them changes. A resume appends to
     the journal first, so it re-evaluates on its own.
3. Emit `EventKind::WorkflowObserved` with a `workflows::Run`: `id = run-id`,
   `label = workflow name` from the scripts dir (or "workflow" when
   unresolved), `start`, `last_activity`, `end = None` and `status =
   "running"` while live. The label is resolved once, on first sight, and
   sanitised to ASCII alphanumerics, `-` and `_`.
4. Skip emitting when `last_activity` did not change since the last probe.

A long tool call writes nothing for minutes. While a known run is quiet for
more than 60 s and less than 30 minutes, the probe restamps `last_activity`
with the current time, at most once a minute. Past 30 minutes it stops.

Cost: two stats per terminal run, three per dead run, one readdir plus one
stat per file for a live run. The journal is not parsed on this path. The
snapshot is read once, when the run ends.

`Spans::observe_workflow` stores the run. `Spans::status` returns 4
(delegating) while a run is open and the root would otherwise be idle.
`Spans::expire` closes a run 120 s after `last_activity` with status
`stalled` if the snapshot never arrives. Closing the session marks open runs
`interrupted`.

### Workers

The run's agents are workers. They are not children of the root and do not
count in `children`. The full scan reads the agent transcripts of the runs
the probe holds as live and emits `EventKind::WorkerObserved` with each
worker's bounds, its `description` and `workflowPhase` from the meta file,
and the journal's label and phase when the meta has none. A worker ends
when the journal has a `result` or `failed` line for it. Backfill reports the
workers of a finished run.

### Wiring

- `scan::run` wakes every 5 s. `Scanner::workflows` runs on every wake. The
  full pass that reads transcripts runs on the first wake, on every fourth
  quiet wake (20 s), on a rescan notify, and on a live-view change.
- `Scanner::workflows` runs before `Scanner::scan`.
- The rescan notify fires on a `Rescan` hook action and on a root `RunEnd`
  from a harness whose rules set `rescans_on_run_end`. So the probe runs on
  the transition that would otherwise paint the root idle.

## Tests

`tests/workflows.rs` covers the probe: live, terminal, resumed and dead runs,
the label, the heartbeat restamp, the stall cap, and the backfill request.
`tests/workflow_model.rs` covers the run and worker records in the store.
