# Distribution and installation plan

Working plan for shipping `switchboard`. This records the
decisions we settled on and the specs that follow from them. It is not a spec
for the daemon itself.

Status (2026-11-18): the packages, the `setup` subcommand, the release pipeline
and the update check are not built. Today's install is `scripts/install`; see
`INSTALL.md`. Per-task status is in `IMPLEMENTATION_PLAN.md`.

## High-level plan

- Ship prebuilt binaries. Do not require users to install Rust or compile.
- Linux: `.deb` and `.rpm` are the primary packages. No AppImage or Flatpak.
- macOS: Homebrew tap first, with a signed and notarized `.pkg` as the
  fallback.
- Every install includes a systemd user unit on Linux and a launchd agent on
  macOS. The daemon is started by the service manager, not by the user.
- Updates check GitHub Releases. No apt/dnf repository in v1.
- Desktop integration is the product. "Batteries included" means the install
  detects the environment and makes navigation work without hand-editing.
- Keep the daemon simple. Installation logic lives in a short-lived `setup`
  subcommand, not on the event path.

## Package matrix

| Platform | Architecture | Artifact | Service |
| --- | --- | --- | --- |
| Linux (Debian/Ubuntu) | x86_64, aarch64 | `.deb` | systemd user unit |
| Linux (Fedora/RHEL) | x86_64, aarch64 | `.rpm` | systemd user unit |
| macOS | universal (x86_64 + arm64) | Homebrew tap, signed `.pkg` | launchd agent |

The binary has no system sqlite dependency (`rusqlite` is bundled) and no
libX11 link dependency (`x11rb` is pure Rust). Runtime dependencies are libc
and whatever the active desktop integration calls.

## Installation model

Packages drop the binary in the usual place and install the user unit. They do
not build from source. Source builds stay available for packagers only.

The installed unit runs the daemon as a user service. On Linux it is
`WantedBy=default.target`. On macOS a launchd agent starts it at login. The
service should not require a graphical session unless a specific integration
needs one; process discovery works headless.

`setup` is idempotent and runs after install. Packages may call it, but users
can run it manually. It delegates detection to the existing `Wm` backends and
does not duplicate integration logic.

## `switchboard setup` spec

Purpose: make a fresh install navigable with one command.

```
switchboard setup [--apply] [--check] [--config PATH] [--no-service] [--force]
```

Default (no flags): detect the environment, print the config that would be
written and the integration steps, write nothing. Exit 0.

- `--apply`: write the config and enable the service. Run the integration steps
  that can be automated. Ask before destructive changes unless `--force`.
- `--check`: detect and report whether setup is complete. Write nothing. Exit
  nonzero when something is missing. Intended for CI and diagnostics.
- `--config PATH`: use a specific config path instead of the default.
- `--no-service`: skip service enablement. Useful in containers and tests.
- `--force`: overwrite an existing config and re-apply integration steps.

Detection uses:

- `Wm::detect()` for the window-manager backend.
- `XDG_CURRENT_DESKTOP`, `DESKTOP_SESSION`, `WAYLAND_DISPLAY`, `DISPLAY` for the
  desktop environment.
- `TERM_PROGRAM`, `WEZTERM_*` for terminal integration.
- Existing `session_var` lookup for Sway, i3, Hyprland and X11.

What `setup` writes:

- Config at `$XDG_CONFIG_HOME/switchboard/config` (fallback
  `~/.config/switchboard/config`). Merge with an existing file unless `--force`.
- No unit file. The package owns the unit. `setup` only enables it.

What `setup` prints or applies, by environment:

| Environment | Action |
| --- | --- |
| Sway / i3 | Confirm `SWAYSOCK`/`I3SOCK`; print keybinds to add. |
| Hyprland | Confirm IPC socket; print keybinds to add. |
| KDE Plasma | Print KWin integration instructions. |
| GNOME | Print Shell extension install and enable steps. |
| Generic X11 | Confirm EWMH; print keybinds to add. |
| macOS | Install the launchd agent and print the accessibility permission step. |

`setup` must not:

- Contain per-desktop integration logic. That belongs in the `Wm` backends.
- Run on the daemon's event loop. It runs once and exits.
- Mutate the system without `--apply` and without consent.

## Desktop integration

Full integration means focus and navigation work in the target environment.
Wayland has no cross-compositor window-management API, so each environment gets
its own backend.

| Environment | Backend | Status |
| --- | --- | --- |
| Sway / i3 | i3-ipc (`SWAYSOCK`/`I3SOCK`) | partial |
| Hyprland | Hyprland IPC | partial |
| Generic X11 (MATE, XFCE) | EWMH via `x11rb` | partial |
| KDE Plasma | KWin D-Bus / scripting | not started |
| GNOME | Shell extension or D-Bus | not started |
| macOS (WezTerm, Terminal.app) | Accessibility API, AppleScript | built |

Sway is covered by the i3 backend. GNOME is the hardest: it hides window focus
from external processes, so expect a small Shell extension. That extension is
part of the install story and needs its own enable step.

Navigation is core MVP, including a macOS backend. The macOS backend is built on
the Accessibility API; see the macOS section of `README.md`.

## Release pipeline

GitHub Actions builds and publishes artifacts. One workflow, one release.

Linux:

- Matrix: x86_64 and aarch64.
- Build with `cargo build --release --bins`.
- Package with `cargo-deb` and `cargo-generate-rpm`.
- Include the systemd user unit.
- Emit `.deb`, `.rpm`, and a `.tar.gz` for manual installs.

macOS:

- Build both Apple targets and combine into a universal binary.
- Codesign and notarize in CI. An unsigned build will be blocked by Gatekeeper.
- Emit a signed `.pkg` and the tap artifact.

Homebrew:

- Formula lives in a separate tap repository.
- The formula downloads the notarized artifact and installs the binary and the
  launchd agent.

Every release includes checksums. `switchboard --version` prints the version and
commit. The update check compares that against the latest GitHub Release and
prints a link; it does not auto-install.

## Open items

- Which desktop backend to build first: KDE or GNOME. Sway/i3 and Hyprland are
  already the closest.
- Whether the Homebrew formula ships the launchd agent or relies on `setup`.
- Exact runtime dependencies to declare in `.deb` and `.rpm`.
- How `setup` reports the macOS Accessibility grant. The daemon already asks for
  it at start.
