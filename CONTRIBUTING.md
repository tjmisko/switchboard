# Contributing

Issues and pull requests welcome.

## Issues Templates

| Issue Type | Example |
|---|---|
| Incorrect status | A session shows working after it stopped, or idle while a tool runs. |
| Session missing or doubled | An agent is running and has no row, or has two. |
| Navigation | `next` or `attention` focuses the wrong window, or nothing. |
| Harness update | A new Claude Code, Codex or Pi release changed what Switchboard reads. |
| Dashboard | Times, cost or the timeline are wrong or drawn badly. |
| Feature or integration | A harness, terminal, window manager or bar that is not supported. |

Reports should contain:
1. `switchboard --version`
2.  OS, Window Manager, and Terminal/Multiplexer setup.
3.  Output of `switchboard setup --check`
4.  Context / steps to reproduce

An **incorrect status** report would ideally also contain the output of `switchboard explain PID`, 
taken while the status is incorrect. This will help debug the root cause. *Note that the output 
will contain project and session titles, so strip it of any sensitive information you do not want
to disclose publicly on the internet before submitting.*

## Pull requests
Fixes are welcome without asking first. So are extensions: another harness,
terminal, window manager or bar. For a bigger change, it helps to open an 
issue first, so we can talk through the approach before you put the time in.

A pull request should:
- Change one thing. Use a conventional commit title (`fix:`, `feat:`, `docs:`).
- Come with tests, named `should [behavior] when [condition]`. Backends are tested
  from captured output in `tests/fixtures/`.
- Pass the checks below.
- Include which OSes have been tested thoroughly, and which remain to be tested before merging.
- Stay as simple as possible.
- Hold no personal information: no real host names, home paths or project names
  in code, fixtures or commit messages.

Design notes are in `docs/design/`; start with
[architecture.md](docs/design/architecture.md) and
[glossary.md](docs/design/glossary.md).

## Checks
```sh
cargo test
cargo clippy --all-targets -- -D warnings
(cd web && npm ci && npm run check && npm test)
python3 scripts/smoke.py
python3 scripts/verify-focus.py
```

`scripts/check-linux`, `scripts/check-macos` and `scripts/check-windows` type-check
and lint for another OS from any host; each needs its Rust target installed
(`rustup target add x86_64-pc-windows-gnu` for Windows; `release-check` skips the
Windows check with a warning when it is missing). `scripts/check-features` checks
each Cargo feature set. The Windows port's seams and stubs are mapped in
[docs/windows-port.md](docs/windows-port.md).
`scripts/release-check` runs all of it and the smoke tests; run it on a Linux
machine and on a Mac before any tag.

Build debug binaries before `smoke.py`, and release binaries before
`verify-focus.py`. The smoke test uses a temporary pseudo-terminal, runtime,
state directory, and HTTP port. The focus test uses the running desktop,
temporarily changes focus, and restores the previous pane and window. It reports
client-to-verification, receipt-to-dispatch, and receipt-to-verification
percentiles separately.

The crate is not formatted with rustfmt as a whole. Format only the files you
change
