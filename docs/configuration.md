# Configuration

## Environment

| Variable | Default |
|---|---|
| `SWITCHBOARD_RUNTIME_DIR` | `$XDG_RUNTIME_DIR/switchboard` |
| `SWITCHBOARD_STATE_DIR` | `$XDG_STATE_HOME/switchboard`, or `~/.local/state/switchboard` |
| `SWITCHBOARD_LISTEN` | `127.0.0.1:8788`; `off` disables HTTP |
| `SWITCHBOARD_RECORD` | `dashboard`; `history` or `nothing` keep less |
| `SWITCHBOARD_SUMMARIZE` | unset; the command that writes session summaries, `off` for none |
| `SWITCHBOARD_PRICES_URL` | unset; a price file or URL, `off` for no fetch |
| `SWITCHBOARD_CONFIG` | `$XDG_CONFIG_HOME/switchboard/config`, or `~/.config/switchboard/config` |
| `SWITCHBOARD_BAR_WIDTH` | `1400`; pixels the Waybar slot labels share |
| `SWITCHBOARD_KITTY_SOCKET` | unset; a kitty socket path with `{pid}` |
| `SWITCHBOARD_CLAUDE_PROJECTS` | `~/.claude/projects` |
| `SWITCHBOARD_PROJECTS` | `$XDG_CONFIG_HOME/switchboard/projects.json`, or `~/.config/switchboard/projects.json` |

## The config file

The `config` file holds settings one per line; `#` starts a comment:

```
record dashboard    # nothing | history | dashboard
listen 127.0.0.1:8788
```

`record` is what the daemon keeps beyond the live board. `nothing` keeps no
history and starts from an empty board; `history` keeps the SQLite history;
`dashboard` also serves it over HTTP on the `listen` address. With no file the
value is `dashboard`. `SWITCHBOARD_RECORD` and `SWITCHBOARD_LISTEN` win over the file.
`switchboard config record history` rewrites the line; restart the daemon after.

A `wrapper` line names a command prefix that runs another command after `--`,
such as a build queue. The command it wraps is then categorized, not the wrapper.
The line may repeat:

```
wrapper queue run    # queue run -- cargo test counts as cargo test
```

## Session summaries

Off by default. A `summarize` line in the config file names a command, and the
daemon runs it once for each Claude or Codex session that ends:

```
summarize claude -p --model haiku
```

The rest of the line is passed to `sh -c`, and a `#` starts a comment as on any
other line. `SWITCHBOARD_SUMMARIZE` wins over the file. Restart the daemon after
changing either.

The command gets a prompt on stdin: short instructions, then the session's user
and assistant prose. Tool calls, tool output, thinking and subagent turns are
left out, each message is cut at 2,000 characters, and the middle of a session
over 48 KiB is dropped. It should print one JSON object,
`{"name", "description", "tasks", "summary"}`; any other text is kept as the
description and summary. So the command can be a model CLI or a script of your
own. It also sees `SWITCHBOARD_SESSION_ID`, `SWITCHBOARD_TRANSCRIPT` (the
transcript file), `SWITCHBOARD_HARNESS`, and `SWITCHBOARD_SUMMARY=1`.
`switchboard-hook` does nothing when `SWITCHBOARD_SUMMARY` is set, so an agent
the command starts is not tracked or summarized in turn.

Whatever the command does with the prompt is up to it: a model CLI sends the
session text to that model's provider, at that provider's price per session.

One command runs at a time, in `STATE/summaries`, and is killed with its children
after 120 seconds. A session with no user prose, or under 200 bytes of it, is
skipped, and so is one whose record is newer than its transcript. Records are
`STATE/summaries/SESSION.json`, mode 0600. `/api/summaries` serves them and the
dashboard shows them on a session's hover and pinned card.
`switchboard summarize SESSION` runs the command for one session now. Sessions
that end while the daemon is stopped are not summarized until then.

## Plan usage

With `record dashboard` the daemon keeps readings of each plan limit. A `plan`
line names a usage service's file to read them from, once a minute:

```
plan /home/user/.cache/usage/current.json
```

The path is used as written; `~` is not expanded. The file is JSON with
`connections.NAME.{kind, fetched_at, windows}`, where `kind` is `claude` or
`codex`. Only the first connection of each kind is read. The daemon warns once
when the file is unreadable or lists no windows.

With no `plan` line the daemon polls instead: it asks Anthropic's usage endpoint
every five minutes with the Claude Code login, and reads Codex limits from the
newest rollout files. Restart the daemon after changing the line.

## Prices

Costs that a harness does not report are estimated from list prices. A `prices`
line names where they come from, a file or a URL:

```
prices /home/user/.config/switchboard/prices.json
```

The path is used as written; `~` is not expanded. The file is JSON in the shape
of OpenRouter's model list: `data[].{id, pricing}`, where `pricing` holds
`prompt` and `completion` as dollars per token in strings, and optionally
`input_cache_read` and `input_cache_write`. A file is read in place and nothing
is fetched. `prices off` fetches nothing: a copy fetched earlier is still used,
and without one the costs no harness reported are unknown.

With no `prices` line, and only with `record dashboard`, the daemon fetches the
public model list at `https://openrouter.ai/api/v1/models` with `curl`. It does
so when the dashboard asks for usage and the copy in `STATE/openrouter-models.json`
is over six hours old, and after a failure it waits ten minutes. The request
carries no account, key or session data. `SWITCHBOARD_PRICES_URL` takes the same
values and wins over the line. A changed line is picked up at the next refresh.

`pricing off` turns cost estimates off: no prices are fetched or read, and the
API and dashboard carry no cost or billing route. Plan limits still show.
`pricing on` is the default.

## Billing

Each session's cost counts as plan usage or as metered spend. Claude Code and
Codex count as plan usage; other harnesses are metered. Claude Code counts as
metered when `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX` or
`CLAUDE_CODE_USE_FOUNDRY` is set in its environment, or when its model id is a
Bedrock or Vertex one. `switchboard-hook` reads those three flags and no other
variable to decide this; it never reads a key.

An API key is not detected. A `billing` line says how a harness is billed,
optionally only under a directory. The line may repeat:

```
billing metered claude
billing metered claude /home/user/work/client
billing plan codex /home/user/personal
```

The route is `plan` or `metered`, and the directory must be absolute. A session
whose working directory is under a line's directory uses that line, and the
longest such directory wins. Otherwise the line without a directory applies,
then the flags and model id, then the harness default. Setting the same harness
and directory twice is an error.

## Cargo features

`history` and `dashboard` are on by default; a build without them has no SQLite
code or no HTTP server. `attention` is off by default; see
[attention.md](attention.md). `bar` is off by default and adds `switchboard ui`
on Wayland; see [bars.md](bars.md). `scripts/check-features` checks each combination.

## Project names

`projects.json` maps an absolute directory to a short and a full project name.
The longest matching directory wins, and either name may be left out:
`{"/home/user/src/switchboard": {"short": "sb", "full": "switchboard daemon"}}`.
The short name is read when a session is discovered. The full name is read when
the bar renders.

## Files and storage

The runtime directory contains `commands.sock`, `hooks.sock`, `events.sock`,
`live.json`, and the daemon lock. Runtime and state directories are private.
Only one daemon can own a runtime or state directory. HTTP accepts loopback
addresses only.

The single store owner applies each batch, then hands its records to a history
thread that writes them to SQLite. Each batch contains at most 64 records. A
failed write is retried with backoff.

Events live in `STATE/history.sqlite`. Restart replays the events of sessions
that were still running and reconciles process lifetimes using boot ID, PID,
and starttime. Unreadable rows are skipped. Events of ended sessions are
deleted after 14 days. SIGINT and SIGTERM stop the sources and drain accepted
records.

The replaceable live feed is separate from the journal. It publishes after
changed batches, with no publication timer. Encoding and file replacement run
outside the store. Navigation and publication receive independent latest values.

## HTTP

HTTP answers only requests whose `Host` is a loopback name, so a page on another
site cannot read it through a rebound DNS name.

`GET /api/timeline?day=YYYY-MM-DD` clips maintained status spans to a local day.
Times are millisecond offsets from `t0`; null durations remain open. Responses
support gzip and ETags. `/api/live` returns the contents of
[live.json](live.md).

`switchboard query` and `/api/query/` answer questions about a session from the
history store; the contract is in [query.md](query.md).
