# Dashboard port

The frontend comes from an earlier dashboard. Its CSS, render
model, field guide, and existing tests are unchanged. The HTML adds `backend.js`
before `app.js`. Application changes are limited to the data boundary and
features absent from switchboard.

`backend.js` adapts the compact Rust envelope to the existing render model:
millisecond offsets become timestamps and legacy display durations, child spans
become sub-bars, and live tails clamp to the reader's clock. The HTTP contract
stays compact. Conditional requests reuse ETags while open tails keep growing.
Cached historical days paint immediately and revalidate in the background so
late usage revisions can update them.

The existing calendar, zoom, frozen gutter, session grouping, tooltips, pinned
cards, themes, keyboard controls, agents-aloft chart, and project view remain.
Costs show provider-reported amounts; missing cost remains unknown. Tokens come
from switchboard's session details. Pricing estimates, investigations, generated
summaries, and memory collectors are not reintroduced.

Validation:

```sh
node --test web/*.test.js
node scripts/dashboard-smoke.cjs
```

The browser test starts temporary Rust and reference servers with the same
timeline. It compares chart geometry and pixels, then exercises the controls,
field guide, live-tail growth, and HTTP 304 handling. It uses an installed or
npm-cached Playwright driver and a cached Chromium executable. Overrides are
`PLAYWRIGHT_MODULE`, `PLAYWRIGHT_CHROMIUM`, and `SWITCHBOARD_DASHBOARD_WEB`.
Screenshots are written to `artifacts/dashboard/`.
