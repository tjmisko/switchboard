# Query API

A read-only way to ask what switchboard knows about a session. Three commands,
`whoami`, `session` and `list`, with HTTP mirrors. `session` and `list` carry
`"v": 2` (`--v1` and `?v=1` give the v1 shape, see Stability); `whoami` is always
`"v": 1`. Times are epoch milliseconds.

## whoami

```
switchboard query whoami [--pid PID]
```

Prints the calling session as one JSON object on stdout:

```json
{"v":1,"harness":"claude","provider":null,"model":"claude-opus-4-5",
 "session":"6f1c...","parent":null,"subagent":null}
```

`provider`, `model` and `parent` are null when unknown. `subagent` is always null
in v1.

Lookup order:

1. Walk the ancestors of `--pid` (default: the caller's parent), up to 64 steps,
   and match a process by pid, starttime and boot id in `live.json`.
2. Without `--pid`, match `CLAUDE_CODE_SESSION_ID`, `CODEX_THREAD_ID`,
   `PI_SESSION_ID` or `OPENCODE_SESSION_ID` against the sessions in `live.json`.
3. Without `--pid`, look the same variables up in the history database.

Ancestors come first because a nested harness inherits its parent's environment.
With `--pid`, only step 1 runs.

Exit codes:

| Code | Meaning | Stdout |
| --- | --- | --- |
| 0 | found | the object above |
| 2 | bad arguments | `{"v":1,"error":"..."}` |
| 3 | not inside a known session | nothing |
| 4 | switchboard unavailable | nothing |

Unavailable (4) means `live.json` is missing or malformed, is older than feed
version 2, or the process that published it is dead (a stale file left by a
stopped daemon). Step 3 runs only when `live.json` is healthy but has no match.

`whoami` never uses the network and never waits on the daemon. The live.json path
is a file read and a few `/proc` lookups. The database step opens read-only with a
50 ms busy timeout, so a locked database gives exit 3 well inside the 100 ms
ceiling.

## session

```
switchboard query session <session-id | pid[:starttime]> [--json] [--v1]
```

Identity and totals for one session. A target that is all digits (optionally
`:digits`) is a process; anything else is a session id. A process resolves to its
latest session and lists all of its sessions in `sessions`.

Without `--json` the output is a plain-text summary. With it:

```json
{"v":2,"found":true,"session":"6f1c...",
 "harness":"claude","provider":"anthropic","model":"claude-opus-4-5",
 "parent":{"session":"a0b1...","kind":"resume"},"cwd":"/home/me/switchboard",
 "sessions":[{"session":"6f1c...","first_start":1730900000000,"last_end":1730903600000}],
 "process":{"pid":1234,"starttime":5678,"boot":"<hex>","harness":"claude",
            "project":"switchboard","title":"...","observed_at":1730900000000,"ended_at":null,
            "cwd":"/home/me/switchboard","parent":{"pid":1200,"starttime":5000,"boot":"<hex>"}},
 "usage":{"models":[{"model":"claude-opus-4-5","provider":"anthropic","messages":12,"input":1000,"output":500,
                     "cache_read":9000,"cache_create":300,"cost_micros":420000,
                     "cost_complete":true,"reported_messages":0}],
          "input":1000,"output":500,"cache_read":9000,"cache_create":300,
          "cost_micros":420000,"cost_complete":true},
 "tools":{"calls":{"count":40,"ms":61000,
                   "by_category":[{"category":"shell","count":10,"ms":9000}],
                   "by_writer":[{"writer":"claude","count":40,"ms":61000}]},
          "waits":{"count":3,"ms":12000,"by_writer":[{"writer":"claude","count":3,"ms":12000}]}},
 "children":{"count":1,"items":[{"id":"a1","label":"Explore","start":1,"end":2}]},
 "runs":{"count":4,"first_seen":1730900000000,"last_seen":1730903600000,
         "by_status":[{"status":"working","count":2,"ms":50000}]}}
```

`process` is null when no process is known for the session. `harness`, `provider`,
`model` and `parent` come from the session record and are null when unknown;
`parent` is `{session, kind}`. `process.parent` is null when the parent process is
unknown. `sessions` comes from the process's bindings, with a null `last_end` for a
session still bound; a process with no bindings falls back to its runs. `usage`
models are grouped by model and provider, and a message is priced with its own
provider, else the session's. `cost_micros` is
millionths of a dollar, from the reported cost when present, else the cached price
catalog; it is null when nothing could be priced, and `cost_complete` is false when
some messages were not. The price catalog is read from its cache file only, never
the network.

Not found is `{"v":2,"found":false,"query":"<target>"}`.

## list

```
switchboard query list [--project P] [--harness H] [--provider P]
                       [--status S] [--since T] [--until T] [--after CURSOR] [--limit N] [--json] [--v1]
```

Sessions newest first by last seen:

```json
{"v":2,"limit":50,
 "sessions":[{"session":"6f1c...","first_seen":1,"last_seen":2,"status":"idle",
              "harness":"claude","project":"switchboard","process":"1234:5678:<boot hex>",
              "provider":"anthropic","model":"claude-opus-4-5",
              "parent":null,"cwd":"/home/me/switchboard"}],
 "next":"1730903600000:6f1c..."}
```

- `status` is the status of the session's latest run; `harness`, `project` and
  `process` are null when the process is not in the database.
- `provider`, `model` and `parent` come from the session record, `cwd` from the
  process. `harness` prefers the session record. `--provider` matches the session's
  provider; `--harness` matches `harness`. `--provider` is an error with `--v1`.
- `--since` keeps sessions last seen at or after T; `--until` keeps sessions first
  seen at or before T. T is epoch milliseconds, RFC 3339 or `YYYY-MM-DD` (UTC).
  Over HTTP only epoch milliseconds are accepted.
- `--limit` defaults to 50 and is capped at 1000; 0 is an error.
- `next` is null on the last page. Pass it back as `--after` for the next page; it
  is `last_seen:session` and pages without repeats or gaps.
- `--status` takes a status name; an unknown one is an error.

## Errors and exit codes

Every error is `{"v":2,"error":"message"}`, or `"v":1` for `whoami` and under `--v1`. `session` and `list` print it on stdout
with `--json` and as `error: message` on stderr without. `whoami` always prints
JSON on stdout for errors.

| Code | `session` | `list` |
| --- | --- | --- |
| 0 | found | ok, including an empty list |
| 1 | error: database missing, locked, bad schema, bad query | same |
| 2 | bad arguments | bad arguments |
| 3 | not found | never |

A build without the `history` feature exits 1 for `session` and `list`.

## Without the daemon

`session` and `list` open `history.sqlite` read-only and never start or wait on the
daemon. The database must be at schema v11 or newer, so a store last written by an
older daemon is refused with exit 1 until the daemon has run once and migrated it.
A schema newer than the binary is refused as well. `whoami` needs a live daemon for
steps 1 and 2 (exit 4 without one); it does not fall back to the database when the
daemon is down.

## HTTP

Loopback only, same port as the rest of the API. The body is the same JSON the CLI
prints.

- `GET /api/query/session/<id>`: percent-encoded session id. Takes a session id
  only, not a pid.
- `GET /api/query/list?project=&harness=&provider=&status=&since=&until=&after=&limit=`.
- `GET /api/query/whoami?pid=`: pid is required and must be a positive integer.
  Runs the `--pid` lookup, so no environment or database fallback.

Add `v=1` to `session` and `list` for the v1 shape; `v` must be 1 or 2.

| Status | Meaning |
| --- | --- |
| 200 | ok, including `"found":false` |
| 400 | bad parameter or argument; unknown parameters are rejected |
| 404 | unknown route; `whoami`: not inside a known session (exit 3) |
| 500 | the query failed |
| 503 | the database is missing, unreadable or has an unsupported schema; `whoami`: switchboard unavailable (exit 4) |

## Stability

v2 field names and meanings do not change; fields may be added. `--v1` and `?v=1`
keep the v1 output (no identity fields, no `provider` filter, usage priced without
the persisted provider, `sessions` from runs) for one release. `whoami` stays v1.
Events are not part of the API.
