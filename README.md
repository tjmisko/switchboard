# Switchboard

Switchboard finds the coding agents running on your machine(s), displays their
status from a menu bar, and provides custom bindings so you can jump to any of them with a keypress.

Since Switchboard already records status, you opt into status recording, which 
presents a timeline of your session data served over a local dashboard. Your status
data never leaves your machine.

Switchboard integrates with Claude Code, Codex, Pi and OpenCode terminal harnesses currently,
with more integrations on the way. It also supports parsing status datagrams
from any harness or similar tool sent over socket.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/tjmisko/switchboard/main/install.sh | sh
```

This installs the latest release under `~/.local` and starts the daemon as a
systemd user service on Linux or a LaunchAgent on macOS. It asks before adding
hooks to each agent configuration it finds. See [INSTALL.md](INSTALL.md) for
details.

| Platform | Window managers | Terminals |
|---|---|---|
| Linux x86_64 and aarch64, glibc 2.17+ | Hyprland, sway, i3, X11, GNOME on Wayland with the Window Calls extension | Alacritty, WezTerm, kitty, tmux |
| macOS 11+, Apple silicon and Intel | Accessibility (built in) | Terminal.app, WezTerm |

## Use

Switchboard provides the commands below, which can be bound to
global keys for fast navigation into terminal windows containing
agent sessions from inside any app.

```sh
# navigation commands: bind to keys in your compositor
switchboard next         # focus next session on the board (e.g. Super+Right)
switchboard prev         # focus prev session on the board (e.g. Super+Left)
switchboard attention    # focus the session with the most urgent status (e.g. Super+A)

# terminal only
switchboard watch        # live board in a terminal
switchboard list         # every session and its status
```

On macOS Ctrl+Alt+Right, Ctrl+Alt+Left and Ctrl+Alt+A work once the installer
has run. On Linux you bind the commands in your compositor.
[Key bindings](docs/keybindings.md) shows how for each platform, and how to
change them.

Sessions are found from the process table. Status comes from hooks: without
them a session is listed with unknown status.

## Documentation

| | |
|---|---|
| [Usage](docs/usage.md) | commands, navigation, hooks, limits |
| [Configuration](docs/configuration.md) | environment, config file, session summaries, HTTP |
| [Key bindings](docs/keybindings.md) | binding and changing the keys on each platform |
| [Bars and pickers](docs/bars.md) | Waybar, the macOS menu bar, Polybar, or any bar that runs a command |
| [macOS](docs/macos.md) | Accessibility, Terminal.app, hotkeys |
| [live.json](docs/live.md) | the published feed, for your own consumers |
| [Query API](docs/query.md) | ask about a session from a script or an agent |
| [Reported sessions](docs/reports.md) | report sessions from another tool |
| [Task sources](docs/tasks.md) | list services that run for agent sessions |
| [Federation](docs/federation.md) | show and navigate to sessions from other hosts over ssh |
| [Operator attention](docs/attention.md) | optional record of which window you focus |
| [Readers](docs/readers.md) | the datagrams a reader window sends |
| [Architecture](docs/design/architecture.md) | how the daemon is put together |

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. The web icons are from
Bootstrap Icons; see [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES).
