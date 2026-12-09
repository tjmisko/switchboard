# Dashboard

The dashboard is one page, `web/index.html`, which loads `app.js` as an ES
module; `app.js` imports `model.js` and `backend.js`. The sources are strict
TypeScript (`web/*.ts`). `tsc` compiles them into `web/dist/`, which is
committed, so a cargo build needs no Node; the daemon compiles `web/dist/` in
and serves it on the `listen` address. `web/types.ts` holds the payload types,
written by hand from the Rust that builds each payload.

`backend.ts` adapts the compact timeline envelope to the render model:
millisecond offsets become timestamps and display durations, child spans
become sub-bars, and live tails clamp to the reader's clock. The HTTP contract
stays compact. Conditional requests reuse ETags while open tails keep growing.
Cached historical days paint immediately and revalidate in the background so
late usage revisions can update them.

Costs show provider-reported amounts; missing cost remains unknown. Tokens come
from the usage the daemon records for each session. Session summaries are
optional and come from `/api/summaries`; see
[configuration.md](../configuration.md#session-summaries).

## Design notes

- Topline: cumulative session time − tool wait − permission wait = useful agent time.
  Useful time is the working spans: working time and subagent activity, minus tool
  waits, subagent attention and suspect tails. Aloft spans keep tool waits and drop
  only permission and attention waits; average parallelism and the agents chart's
  main series read them, and the working series reads the useful spans.
- The "while agents ran" bar splits wall clock, never agent-hours, into three
  disjoint parts that sum to the running time. Recovery wins its overlap with
  attending. A full recovery once buried real typing; ending it at the first
  submit is what keeps prompting honest.
- A context is a session (an agent window, or a reader window attached to it),
  a project (a terminal or editor whose foreground process is in a known
  project), or elsewhere (everything else, which costs nothing). A session and
  its own project are compatible. A visit engages after `switch_engage_ms`
  (2 s), or on input while focused, or on a submit to it. The anchor is the last
  engaged context.
- Engaging an incompatible context is a switch (`session` or `project`).
  Engaging the anchor again after more than `excursion_limit_ms` (10 min) is a
  `resumed` switch. A project anchor narrows to a session, never the reverse. The
  first engagement of a local day is never a switch.
- Each switch charges `switch_recovery_ms` (60 s) forward, or until the first
  submit to the target if sooner; a project target has no submits, so it pays
  all 60 s. A submit is the lane going to working from a status that was not
  running. The daemon's rule is `src/model/operator.rs`; its rows reach
  `backend.ts` as `operator`. The dashboard still renders from `contextSwitches`,
  which applies the session part to the focus data.
- Presence is activity plus focus arrivals, each extended by `awayAfterMs`. With
  no activity stream nobody is assumed away. With no focus stream, steering and
  the wall-clock split show — rather than a flattering guess.
- Suspect lanes are clipped at `suspect_since` by `clipSpanMs`, which must match
  the server: a span starting at the cut is dropped, one ending there is kept.
- Sub-5 s `idle` blips between running intervals are absorbed once, where the
  payload lands, so every view agrees.
- Uninterrupted-stretch bars carry time in width only. Widths are rounded to the
  minute and each bar rounds on its own, so equal minutes get equal pixels.
- Bars are keyed by session id (else `pid:<n>`), never by name, so a rename never
  splits a bar.
- Only today's window polls, never in a hidden tab, and the interval runs from
  completion. Closed days are cached and prefetched one at a time in the
  direction of travel. A response for a day no longer on screen is dropped.
- Missing cost stays unknown, never $0. Cost is not clipped at a suspect tail.

Validation, from `web/` (Node 22.18 or later runs the tests as TypeScript):

```sh
npm ci
npm run check   # tsc --noEmit, strict
npm run build   # rewrites web/dist; commit it with the source
npm test
```

CI fails when `web/dist` differs from what `npm run build` writes.
`tests/web_payloads.rs` renders each payload from the Rust serializers into
`web/fixtures/`, where `satisfies` checks it against `web/types.ts`; the Rust
test fails when a serializer changes, and `npm run check` fails when the types
no longer fit. Regenerate the fixtures with `SWITCHBOARD_WRITE_FIXTURES=1`
(`--features attention` for `attention.ts`).

## Retrospectives (`/retro.html`)

A second page charts a finished run from preserved data rather than the live
timeline: stacked context tokens or list cost per minute, broken down by model,
stage or phase, with a strip of agents active each minute and the run's events
marked. A run is a descriptor plus CSVs under `web/retro/`; `<id>.json` names the
columns that make up each series, the time ranges and the events. Each file is
listed in `asset()` in `src/web.rs`, so adding a run means adding its routes. The
shipped run, `example`, is synthetic.

- `retro.html?run=<id>&by=model|stage|phase&metric=context|cost&range=<key>`
  picks the view; the page keeps the choice in the URL.
- `&embed=1` hides the top bar and description, for an iframe pointed at a
  running daemon. **Copy iframe** copies that snippet.
- **Export for iframe** downloads one self-contained HTML file (styles, scripts
  and CSVs inlined, no requests), for embedding where the daemon is not running.
  `scripts/export-retro <id> <out.html> [by=…] [metric=…] [range=…]` writes the
  same file with node.

`web/retro-model.ts` is the DOM-free half (CSV parsing, series folding,
stacking, the standalone builder), covered by `web/retro-model.test.ts`, which
also checks that every column a shipped descriptor names exists in its CSV.
`web/retro.ts` is the DOM. The export inlines the compiled model and view as
one module script.
