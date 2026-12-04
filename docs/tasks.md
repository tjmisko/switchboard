# Task sources

A tool that runs services for agent sessions (a process manager, a compose
wrapper, a tmux or CI exporter) can list them on the board. It writes a JSON
snapshot file, and a `tasks` line in the [config file](configuration.md) names
it:

```
tasks compose /run/user/1000/compose/tasks.json
```

A line is `tasks <name> <path>`. `name` follows the `source` rules in
[providers.md](providers.md) and may appear once. `path` is absolute. There may
be several lines, one per source, and there is no default. Restart the daemon
after editing.

## The file

```json
{"v":1,"tasks":[
  {"id":"t-1","name":"dev","session":"abc","command":"npm run dev",
   "start":1730900000000,"port":5173,"state":"ready"}
]}
```

The file is the whole truth for its source: every snapshot lists every task.
Replace it with a rename so a reader never sees half a file.

Top level:

- `v`: `1`. Any other value and the file is ignored.
- `tasks`: an array. At most 512 entries are read.
- `available`: optional. `false` means the source is down and lists nothing.

Each task, required:

- `id`: unique within the source and stable across snapshots.
- `name`: shown on the dashboard.
- `session`: the agent session the task belongs to, as the harness names it.
  Letters, digits, `-` and `_`. May be left out or `null` when `agent_pid` is
  given.
- `start`: milliseconds since the epoch.
- `state`: `starting`, `ready`, `stopping`, `exited` or `failed`.

Optional:

- `command`: the command line. Secrets in it are redacted.
- `port`: the port the service listens on.
- `role`: `service` or `work`. The default is `service`.
- `agent_pid`: the process id of the agent. It is used only when the entry has
  no `session`, and joins the task to the live agent with that pid.

Strings are 1 to 256 characters with no control characters. Unknown fields are
ignored. An entry with a bad field is skipped. A file over 256 KiB or one that
does not parse is ignored and the last good list stays.

## On the board

A listed task is a service of its session. It shows on the dashboard with the
source's name and does not hold the session in Waiting. A task with
`"role":"work"` is work instead, such as a build job: it holds the session in
Waiting until it ends. Tasks for sessions Switchboard does not know are
ignored.

A task ends when its state is `exited` or `failed`, when it leaves the file, or
when the file is removed. One source never ends another's tasks. The daemon
checks the file every second, every five on macOS, and reads it again after a
restart.
