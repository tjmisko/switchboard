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

There is no live registry on disk. Sessions accumulate runs: one session on
this machine has 13 runs and 2475 agent metas. The per-session cap of 128
metas in `Scanner::scan` silently skips the live run there.

## Design

Treat each live run as one child of the root. Do not create children for
the run's agents on the live path.

Add `Scanner::workflows(&mut self, base, roots, at) -> Vec<Event>`. For each
Claude root with a session id:

1. Resolve the project dir the same way `scan` does.
2. List `<session-id>/subagents/workflows/`. For each `wf_*` dir:
   - stat `<session-id>/workflows/<run-id>.json` and the run's
     `journal.jsonl`.
   - If the snapshot exists and its mtime is at or after the journal
     mtime, the run is terminal. Emit nothing unless this scanner
     previously reported the run as open; then emit one final observation
     with `end = Some(snapshot mtime)`. Terminal runs never get a readdir.
   - Otherwise readdir the run dir and take the max mtime over `journal.jsonl`
     and every `agent-*.jsonl`. That is `last_activity`.
   - `start` is the journal's earliest known mtime: record it the first
     time the run is seen and keep it. Fall back to the run dir's mtime.
   - A run with no snapshot whose `last_activity` is more than 120 s old
     and that this scanner never reported open is dead (crash, SIGKILL,
     daemon started long after). Emit nothing and remember its journal and
     run dir mtimes; skip its readdir until one of them changes. A resume
     appends to the journal first, so it re-evaluates on its own.
3. Emit `EventKind::ChildObserved` with `id = run-id`, `label = workflow
   name` from the scripts dir (or "workflow" when unresolved),
   `start`, `last_activity`, `end = None` while live. The label is
   resolved once, on first sight, and sanitised to ASCII alphanumerics,
   `-` and `_`.
4. Skip emitting when nothing changed since the last probe (same
   last_activity, same end). `Spans::observe` also drops unchanged records.

Cost: two stats per terminal run, three per dead run, one readdir plus one
stat per file for a live run. No file contents are read. The journal is not
parsed on this path.

Existing machinery does the rest: `Spans::observe` opens an "artifact"
activity span for the run id, `Spans::status` returns 4 while it is open,
and `Spans::expire` closes it 120 s after `last_activity` if the snapshot
never arrives.

### Wiring

- `scan::run` calls `scanner.workflows` on its own tick of 5 s, separate
  from the 20 s pass that reads transcripts. Simplest shape: a counter in
  the existing loop so the full pass runs every fourth tick, on a rescan
  notify, and on a live-view change. Keep one `Scanner`.
- `Scanner::workflows` runs before `Scanner::scan` and is not subject to
  the 128-meta cap.
- The `rescan` notify already fires on `SubagentStart`/`SubagentStop`.
  Also fire it on `Stop`/`RunEnd` hooks with an empty writer from a Claude
  root so the probe runs on the exact transition that would otherwise paint
  the root idle. Look at `ingest.rs` where `Action::Rescan` is matched.

### Out of scope

- Per-agent spans for the dashboard history (journal parsing, in-flight
  counts). That is a later, slower pass. Do not build it here.
- Changing `Scanner::scan`'s handling of `subagents/workflows/` agent metas.
  Leave it as is.
- Any change to existing comments or docs.

## Tests

Integration tests in `tests/workflows.rs`, using a temp dir under
`std::env::temp_dir()` like `tests/scan.rs`. Set mtimes with
`std::fs::File::set_modified`. Name tests "should … when …".

Cases:

1. should report the run as a live child when the run dir has agent
   transcripts and no snapshot.
2. should report the run ended at the snapshot mtime when a completed
   snapshot is newer than the journal.
3. should keep the run live when a killed snapshot is older than the
   journal (the resumed-in-place case).
4. should emit nothing for a terminal run the scanner never reported open.
5. should emit nothing on a second probe when nothing changed.
6. should find the live run in a session with more than 128 historical
   agent metas across several terminal runs.
7. should set root status to 4 after the observation is applied to a
   `Switchboard`, and to 2 after a `Tick` 120 s past `last_activity`.
8. should resolve the label from `workflows/scripts/<name>-<run-id>.js`
   and fall back to "workflow" when the script is absent.
9. should ignore entries under `subagents/workflows/` that are not `wf_*`
   directories.
10. should not read any file contents (write a journal with invalid JSON
    and assert the probe still reports the run live).
11. should report the run ended when a snapshot is newer than the journal
    but older than the newest agent transcript.
12. should skip a run without a snapshot when its newest activity is older
    than 120 s, on the first and on a second probe.
13. should report a run without a snapshot as live when an agent transcript
    is fresh even though the journal is old.
14. should re-evaluate a skipped dead run when its journal mtime changes.
15. should strip control characters from the label when the script name
    contains them.
