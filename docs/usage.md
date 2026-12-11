# Usage

`switchboard` with no arguments starts the daemon. The installer runs it as a
service, so you rarely start it by hand. Every other command talks to the
running daemon or reads what it published.

## Commands

```sh
switchboard list                  # sessions as JSON, with PID and starttime
switchboard next                  # focus the next session
switchboard prev
switchboard attention             # focus the next session that needs you
switchboard focus PID:STARTTIME
switchboard mode attention        # next and prev visit only sessions that need you
switchboard mode all
switchboard watch                 # live board in a terminal
switchboard metrics
```

`list` supplies the PID and starttime. A bound session ID also works with
`focus`. Discovery alone shows unknown status. Hooks provide status evidence.

`switchboard explain PID` prints the evidence that decided a session's status, how
long ago it opened, and the open evidence that agreed or lost.
`switchboard explain --tasks PID` lists the session's tasks, each with its role and
the signal that decided it.

`switchboard activity idle|active` records the operator's idle and active edges. The
timeline returns them as `activity` spans. An active hold past two hours is
treated as unknown, and so is the time before the first edge.
`examples/hypridle.conf` sends them from hypridle.

`switchboard --help` lists the rest. The bar and picker commands are in
[live.md](live.md), and `query` is in [query.md](query.md).

## Checking an install

```sh
switchboard setup --check
```

It prints one line per check and exits 1 if any failed:

| Check | Fails or warns when |
|---|---|
| `daemon` | none is running, more than one is, or it does not answer |
| `version` | the running daemon is not the installed release |
| `launchd` | a LaunchAgent other than the installer's starts Switchboard (macOS) |
| `path` | another `switchboard` binary is on `PATH` |
| `hooks` | Claude Code, Codex or Pi is installed without Switchboard hooks |
| `access` | the Accessibility grant is missing (macOS) |
| `dashboard` | the dashboard address does not answer |

`switchboard setup --dashboard-url` prints the dashboard address, or nothing
when HTTP is off.

## Navigation

Navigation joins the controlling tty to a terminal pane and its window.
WezTerm must supply `[sbw:GUI_PID:WINDOW_ID]` in the window title.
`integrations/wezterm/switchboard.lua` supplies it. Mappings refresh every two
seconds; unavailable or stale routes return an error. Commands reply at
dispatch. Dispatch runs off the command loop, in command order, and the
compositor event confirms focus within 500 ms.

Current Hyprland uses Lua dispatch; older builds use the legacy fallback. See
the [Hyprland CLI documentation](https://wiki.hypr.land/configuring/core/advanced-configuration/using-hyprctl/).

Bind the commands to keys in your compositor; [keybindings.md](keybindings.md)
has a tested example for each. On macOS Switchboard registers the hotkeys itself;
see [macos.md](macos.md).

## Hooks

`install.sh` offers to install hooks for each agent it finds.
`scripts/install-hooks.sh claude` does it by hand. To edit the configuration
yourself, merge the entries from `examples/claude-hooks.json` into Claude's
existing hook configuration. Do not replace the entire configuration. The
emitter drains stdin, sends only selected metadata, exits silently, and
tolerates a missing daemon.

Permission clears require a matching writer and call ID. When a harness omits
the call ID, attention remains until that writer's stop or a positive child end.
A sibling completion cannot clear it.

## Where status comes from

Claude hooks supply attention. Claude artifact scans supply child identity and
token usage. Scans run on binding changes, rescan hooks, and a 20-second check.
Usage replaces the previous report for the same session and message, including
after resume. Unreported cost stays null.

The Codex observer connects to the app-server control socket,
`$CODEX_HOME/app-server-control/app-server-control.sock` (`~/.codex` by
default). With `SWITCHBOARD_CODEX` set it runs that binary's `app-server proxy`
instead. It only sends `initialize`, `initialized`, `thread/turns/list`,
`thread/read`, `thread/loaded/list`, and `mcpServerStatus/list`. It
reads turn end, turn failure, usage-limit, and token-usage evidence for bound
Codex sessions, and reconnects with backoff. It never starts the daemon.

Pi reports through `integrations/pi/switchboard.ts`. Any other tool can report
through the events socket; see [reports.md](reports.md).

Pi subagents show as children of the session that called the `subagent` tool,
and their usage counts toward it. Their transcripts are read only when the
subagent extension saves each child session in place of `--no-session`: pass
`--session-dir` set to the parent's session file path without `.jsonl`, plus
`/subagents`, and put the child's session id in its result as `sessionId`. The
id is the `id` of the `session` line pi prints first in `--mode json`.

OpenCode v2 reports through the TUI plugin in `integrations/opencode`. It is not
installed for you: add the directory's absolute path to `plugins` in
`~/.config/opencode/cli.json` and restart OpenCode. `switchboard setup --check`
does not look for it.

| Capability | OpenCode |
|---|---|
| Discovery, death, suspend, navigation | yes, by the process name `opencode`; `serve`, `run` and the other non-TUI verbs are skipped |
| Session, run start, end and failure, title | yes, for the session on screen |
| Permission and question dialogs | yes, including those of its child sessions |
| `switchboard query whoami` | yes, from `OPENCODE_SESSION_ID` |
| Usage and cost | no: the plugin reports none. Any usage would be billed as metered, never against a plan |
| Child sessions | no |
| Summaries | no: sessions are in a database, not a transcript file |
| Tool processes | no: tools run under OpenCode's background server, not under the TUI |
| Scheduled wake-ups | no |

## Consumers

The key binding examples (`examples/hyprland.lua`, `sway.conf`, `i3.conf`,
`sxhkdrc`), `examples/waybar.json`, `examples/switchboard.service`,
and `examples/hypridle.conf` are optional integration examples. They are not installed automatically.
`switchboard bar` reads the published file directly. It does not enter the command
queue. Other consumers can read `live.json`; watch its directory and reopen it
after replacement. The contract is in [live.md](live.md).

## Limits

Claude has the most complete hook and artifact path. Codex and Pi processes are
discovered and navigated; Codex is also read by the app-server observer, and Pi
by its extension. OpenCode has lifecycle and dialogs only. Codex hooks use the same emitter vocabulary, but shared
app-server attribution depends on an existing session binding. Codex child
agents are not tracked.

Quiet live roots and observed approvals never expire merely for being quiet.

Inferred child activity expires after two minutes without artifact activity,
except that a child with an open tool call stays live for up to 30 minutes.
Unobserved attention placeholders have the same cap. Flat children are limited
to 128 per session; live publication contains at most 256 roots and reports an
`omitted` count. Text fields are bounded. Artifact files over 64 MiB are skipped;
changed files are read again, without persisted cursors.
