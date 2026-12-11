# Hook events

Every harness reports in one neutral vocabulary. `switchboard-hook <harness> <event>`
takes the neutral name; the installed configs and plugins map each native event to it. The
report column is the `event` field on `events.sock` (see `docs/reports.md`).

| Neutral | Claude Code | Codex | pi | opencode | report |
|---|---|---|---|---|---|
| `SessionStart` | `SessionStart` | `SessionStart` | `session_start`, `session_info_changed`, `model_select` | session selected or renamed | `SessionStart` |
| `SessionEnd` | — | `SessionEnd` | `session_shutdown` | session left or plugin closed | `SessionEnd` |
| `RunStart` | `UserPromptSubmit` | `UserPromptSubmit` | `agent_start` | `session.execution.started` | `RunStart` |
| `RunEnd` | `Stop` | `Stop` | `agent_settled` | `session.execution.succeeded` | `RunEnd` |
| `RunInterrupted` | — | `Interrupt` | — | `session.execution.interrupted` | `RunInterrupted` |
| `RunFailed` | `StopFailure` | — | `agent_settled` after an error | `session.execution.failed` | `RunFailed` |
| `AttentionRaise` | `PermissionRequest` | `PermissionRequest` | `ui_prompt_start`, `herdr:blocked` | `permission.asked`, `form.created` | `AttentionRaise` |
| `AttentionClear` | — | — | `ui_prompt_end`, `herdr:blocked` | `permission.replied`, `form.replied`, `form.cancelled` | `AttentionClear` |
| `ApprovalDenied` | `PermissionDenied` | — | — | — | `ApprovalDenied` |
| `ToolStart` | `PreToolUse` | `PreToolUse` | — | — | — |
| `ToolEnd` | `PostToolUse` | `PostToolUse` | — | — | — |
| `ToolFailed` | `PostToolUseFailure` | — | — | — | — |
| `ChildSpawn` | `SubagentStart` | — | — | — | — |
| `ChildStop` | `SubagentStop` | — | — | — | — |
| `ChildActivity` | — | — | — | — | — |
| `ChildObserved` | — | — | `tool_execution_*` of `subagent` | — | — |
| `Usage` | — | — | `message_end` | — | — |
| `Heartbeat` | — | — | — | — | `Heartbeat` |

- `RunInterrupted` ends the run like `RunEnd`.
- `RunFailed` becomes Limited when the failure is a usage limit.
- `ApprovalDenied`, `ToolEnd` and `ToolFailed` close the call's request like `AttentionClear`.
- These three and `RunInterrupted` are kept for reporters and later use, though the board treats them like `AttentionClear` and `RunEnd` today.
- A Claude Code `ToolEnd` that starts a background task declares it.
- `ToolStart` for a question tool (`AskUserQuestion`, `ExitPlanMode`, `request_user_input`) raises attention.
- A Claude Code `ToolFailed` with `is_interrupt` also ends the run.
- `ChildSpawn` and `ChildStop` rescan transcripts. `ChildActivity` counts as `RunStart`.

Hooks installed by older releases pass native names such as `PreToolUse` or
`PermissionResolved`. Each harness keeps an alias table that maps them to these
names, so those installs keep working.
