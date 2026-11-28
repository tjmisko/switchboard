# Dashboard port

The frontend comes from an earlier dashboard, which
served the retired Go daemon. The HTML adds `backend.js` before `app.js`. The
field guide now sits at the bottom of the one dashboard page.

`backend.js` adapts the compact Rust envelope to the existing render model:
millisecond offsets become timestamps and legacy display durations, child spans
become sub-bars, and live tails clamp to the reader's clock. The HTTP contract
stays compact. Conditional requests reuse ETags while open tails keep growing.
Cached historical days paint immediately and revalidate in the background so
late usage revisions can update them.

The existing calendar, zoom, frozen gutter, session grouping, tooltips, pinned
cards, themes, keyboard controls, agents-aloft chart, and project view remain.
Costs show provider-reported amounts; missing cost remains unknown. Tokens come
from the usage the daemon records for each session. Pricing estimates, investigations, and
memory collectors are not reintroduced. Session summaries are optional and come from
`/api/summaries`; see "Session summaries" in `README.md`.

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
  `backend.js` as `operator`. The dashboard still renders from `contextSwitches`,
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

Validation:

```sh
node --test web/*.test.js
```
