# Switchboard

Switchboard finds the coding agents running on your machine, shows what each one
is doing, and takes you to the one that needs you with a keypress. It also keeps
a timeline of every session and serves it as a local dashboard.

It tracks Claude Code, Codex and Pi. Other tools can report over a socket.

## Install

```sh
curl -fsSL https://raw.githubusercontent.com/tjmisko/switchboard/main/install.sh | sh
```

This installs the latest release under `~/.local` and starts the daemon as a
systemd user service on Linux or a LaunchAgent on macOS. It asks before adding
hooks to each agent configuration it finds. [INSTALL.md](INSTALL.md) has the
options, the layout and rollback.

From a checkout: `scripts/install --restart`.

| Platform | Window managers | Terminals |
|---|---|---|
| Linux x86_64 and aarch64, glibc 2.17+ | Hyprland, sway, i3, X11 | WezTerm, kitty, foot, Alacritty, tmux |
| macOS 11+, Apple silicon and Intel | none needed | WezTerm, Terminal.app |

## Use

```sh
switchboard list         # every session and its status
switchboard next         # focus the next session
switchboard prev
switchboard attention    # focus the next session that needs you
switchboard watch        # live board in a terminal
```

The dashboard is at `http://127.0.0.1:8788`. `switchboard setup --check` reports
whether the daemon, the hooks and the dashboard are working.

Bind `next`, `prev` and `attention` to keys in your compositor;
`examples/hyprland.lua` shows how. On macOS Switchboard registers
Ctrl+Alt+Right, Ctrl+Alt+Left and Ctrl+Alt+A itself.

Sessions are found from the process table. Status comes from hooks: without
them a session is listed with unknown status.

## Documentation

| | |
|---|---|
| [Usage](docs/usage.md) | commands, navigation, hooks, limits |
| [Configuration](docs/configuration.md) | environment, config file, session summaries, HTTP |
| [macOS](docs/macos.md) | Accessibility, Terminal.app, hotkeys |
| [Waybar](docs/waybar.md) | the native bar module |
| [live.json](docs/live.md) | the published feed, with Polybar, eww and i3blocks recipes |
| [Query API](docs/query.md) | ask about a session from a script or an agent |
| [Providers](docs/providers.md) | report sessions from another tool |
| [Federation](docs/federation.md) | show sessions from other hosts over ssh |
| [Operator attention](docs/attention.md) | optional record of which window you focus |
| [Design notes](docs/design/architecture.md) | how the daemon is put together |

## License

Licensed under either of [Apache License 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. The web icons are from
Bootstrap Icons; see [THIRD-PARTY-NOTICES](THIRD-PARTY-NOTICES).
