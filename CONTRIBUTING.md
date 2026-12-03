# Contributing

Design notes are in `docs/design/`; start with
[architecture.md](docs/design/architecture.md) and
[glossary.md](docs/design/glossary.md).

## Checks

```sh
cargo test
cargo clippy --all-targets -- -D warnings
python3 scripts/smoke.py
python3 scripts/verify-focus.py
```

`scripts/check-linux` and `scripts/check-macos` type-check and lint for the other
OS from any host; `scripts/check-features` checks each Cargo feature set.
`scripts/release-check` runs all of it and the smoke tests; run it on a Linux
machine and on a Mac before any tag.

Build debug binaries before `smoke.py`, and release binaries before
`verify-focus.py`. The smoke test uses a temporary pseudo-terminal, runtime,
state directory, and HTTP port. The focus test uses the running desktop,
temporarily changes focus, and restores the previous pane and window. It reports
client-to-verification, receipt-to-dispatch, and receipt-to-verification
percentiles separately.
