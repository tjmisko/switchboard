# Glossary

The key terms, what each type is, and what it guarantees. Each type has a
one-line doc comment that names its term. The guarantees are checked by tests.
Update this file in the same change that adds or renames a type.

| Term | Type | What it is | Guarantees |
|---|---|---|---|
| Harness | `Harness` | The program that runs an agent: Claude Code, Codex, Pi, or one the user configured. | Fixed for an agent's whole life. |
| Session | `String` id | One conversation, named by the harness's own id. | Held by at most one live agent at a time. An agent holds at most one at a time and may hold several in sequence. |
| Agent | `Agent` | One running instance of a harness. One row on the bar. | Its key never changes. Once ended it is never revived. |
| Agent key | `AgentKey` | What makes an agent this agent and not another: a process lifetime, or a serial for an agent reported over the providers socket. | Unique among all agents the daemon has seen. Comparable; nothing else is assumed. |
| Host | `Host` | What an agent runs as, and so how it is known and how it ends: a process, or a report source. | Fixed for an agent's whole life. The agent's key comes from it. |
| Process | `Process`, `ProcessKey` | An OS process read at one instant, and the identity of its lifetime (pid, start time, boot). | A `ProcessKey` is never reused, even when the pid is. |
| Location | `Location` | Where an agent can be reached on screen. | Opaque to the core. Two agents never share one. |
| Pane | `Pane` | The smallest thing a terminal can bring forward by itself: a WezTerm pane, a kitty window, a tmux pane, a Terminal.app tab. | Has exactly one location and one hint for finding its window. |
| Window | `Window` | A top-level window as the desktop lists it. | Its address is unique within one listing. On macOS one window may stand for a whole app. |
| Terminal | `Terminal` | A program that owns panes. | Listed in one table. |
| Desktop | `Wm` | The program that owns windows and keyboard focus. | Does not change while the daemon runs. |
| Focus strategy | `FocusStrategy` | How a desktop brings a session forward and how the result is known. | Chosen once, from the desktop; never changes while the daemon runs. |
| Route | `Route` | How to reach one location: a chain of panes, outermost first, and the window showing the first. | The chain is never empty. The last pane is at the route's location. |
| Harness rules | `HarnessRules` | The per-harness differences the core reads, written once in `harness.rs`. | One value per harness kind; the core never names a harness. |
| Block sighting | `BlockSighting` | An outside observer saw a session blocked or not blocked. | Not journaled; only the answers it produces are. |
| Sighting | `Sighting` | What the store remembers of the last blocked sighting for one agent. | Forgotten when the process dies or suspends and when the session starts or ends. |
| Session snapshot | `Snapshot` | The harness's own server says an agent runs a session with a status since a time. | Journaled as it arrived; rejected when the agent has newer evidence. |
| Unbound hooks | `UnboundHooks` | Hooks that arrived before their session was bound to an agent. | Holds at most 4096; handed back when a snapshot binds the session. |
| Status claims | `StatusClaims` | What one outside source says each location's status is. | Replaced whole on each update; the source names itself. |
| Status | `Status` | What an agent is doing: working, idle, waiting on permission, and so on. | Every agent has exactly one. The numbers on disk never change. |
| Tone | `Tone` | The colour a status is shown in: working, idle, attention or muted. | Every status has one. Presenters colour by tone, never by status. |
| Record | `Record` | What the daemon keeps beyond the live board: nothing, history, or history served as a dashboard. | One value, so a dashboard without history cannot be asked for. A build lacking a feature has no matching value. |
| History | `History` | The one handle the ingest loop holds for everything kept on disk. Off is a real state. | Off opens, journals and writes nothing and never fails the core; a dead writer turns it off once. |
| Feed row | `Row` | One session as `live.json` describes it, read once by `present::read`. | Every field has a value; an unknown status number reads as unknown. |
| Cell | `Cell` | One feed row ready to draw: names resolved, label and tooltip built. | Every bar draws from cells, so they agree on labels and status. |
| Selected | nav state | The row that next and prev move from. | Set by commands, and by focus when no command is in flight. |
| Focused | nav state | The row whose pane has the keyboard, as last observed. | At most one. May differ from selected while a focus is in flight. |

Two pairs are easy to blur and should not be. A pane is not a window: one
window can show many panes, and a tmux pane sits inside another pane. Selected
is not focused: one is the navigation cursor, the other is an observation.
