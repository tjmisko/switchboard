# Dashboard port

The frontend comes from an earlier dashboard, which
served the retired Go daemon. Its CSS, render model, field guide, and tests are
unchanged. The HTML adds `backend.js` before `app.js`. Application changes are
limited to the data boundary and to features the Go daemon did not have.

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

Validation:

```sh
node --test web/*.test.js
```
