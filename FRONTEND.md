# Dashboard port

The frontend comes from an earlier dashboard. Its CSS, render
model, field guide, and existing tests are unchanged. The HTML adds `backend.js`
before `app.js`. Application changes are limited to the data boundary and
features absent from the Go version.

`backend.js` adapts the compact Rust envelope to the existing render model:
millisecond offsets become timestamps and legacy display durations, child spans
become sub-bars, and live tails clamp to the reader's clock. The HTTP contract
stays compact. Conditional requests reuse ETags while open tails keep growing.
Cached historical days paint immediately and revalidate in the background so
late usage revisions can update them.

The existing calendar, zoom, frozen gutter, session grouping, tooltips, pinned
cards, themes, keyboard controls, agents-aloft chart, and project view remain.
Costs show provider-reported amounts; missing cost remains unknown. Tokens come
from the Go version's session details. Pricing estimates, investigations, generated
summaries, and memory collectors are not reintroduced.

Validation:

```sh
node --test web/*.test.js
```
