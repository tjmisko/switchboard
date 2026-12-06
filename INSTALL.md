# Install

## From a release

```sh
curl -fsSL https://raw.githubusercontent.com/tjmisko/switchboard/main/install.sh | sh
```

Works on Linux and macOS. It installs the latest release under
`~/.local`, starts the daemon (a systemd user service on Linux, LaunchAgents on
macOS) and checks that the new version is running. It then asks before adding
hooks to each agent config it finds. Without a terminal to ask on, it changes
nothing and prints the commands. `sh -s -- --yes` or `--no-hooks` answers for
you. Set `SWITCHBOARD_VERSION` for another release.

The macOS builds are currently unsigned and unnotarized. `install.sh` downloads with
curl, which does not quarantine them. For a tarball downloaded in a browser,
run `xattr -d com.apple.quarantine switchboard-*-apple-darwin.tar.gz` before
extracting it.

Run `switchboard setup --check` to check health post-install.

## From a checkout

`scripts/install` builds, stages a versioned release, and flips a `current` link.
Runs on Linux and macOS. Without `--restart` it never touches the service
manager, except to read the running daemon in `--status`.

`install.sh` downloads a release and runs `scripts/install --from <archive> --restart`
from it, so a release and a checkout install the same way.

## Uninstall

```sh
~/.local/share/switchboard/current/scripts/uninstall
```

or, without knowing where it is installed:

```sh
curl -fsSL https://raw.githubusercontent.com/tjmisko/switchboard/main/install.sh | sh -s -- --uninstall
```

It stops and removes the LaunchAgents or the systemd unit, the program under the
prefix, the runtime, cache and log files, the macOS launcher, and the
`switchboard-hook` entries in `~/.claude/settings.json` and `~/.codex/hooks.json`
(other hooks stay). It also removes what older installs left: the
`io.github.tjmisko.switchboard` agent, `switchboard-ctl` links and hooks, and the
Waybar unit and library.

Config (`~/.config/switchboard`) and history (`~/.local/state/switchboard`) stay.
`--purge` removes them too and resets the Accessibility and Automation grants of
`switchboard-launch`, so a reinstall starts from scratch. `--dry-run` lists what
would go. `--prefix DIR` matches an install made with one.

It never edits `wezterm.lua`: it prints the lines that load `switchboard.lua`.
The `pcall` form that `install-hooks.sh wezterm` prints keeps WezTerm working
once the file is gone; an older bare `dofile` does not.

## Layout

Prefix defaults to `~/.local`. The base name is the `name=` line at the top of the script.

```
$prefix/share/switchboard/releases/<ver>/{switchboard,switchboard-hook,switchboard.lua,switchboard.ts}
$prefix/share/switchboard/releases/<ver>/scripts/{install,install-hooks.sh,uninstall}
$prefix/share/switchboard/releases/<ver>/examples/{claude-hooks.json,codex-hooks.json}
$prefix/share/switchboard/current -> releases/<ver>
$prefix/bin/{switchboard,switchboard-hook} -> $prefix/share/switchboard/current/<bin>
```

Linux adds:

```
$prefix/share/systemd/user/switchboard.service
```

macOS adds `scripts/install-launchd.sh`, `scripts/switchboard-launch.c` and
`examples/{switchboard,switchboard-ui}.plist` to the release; `--restart` loads the
LaunchAgents from them.

`<ver>` is `<Cargo version>+<git short sha>`, with `-dirty-<stamp>` for a dirty tree.
`switchboard --version` and `switchboard-hook --version` print `<bin> <ver>`.
`$prefix/share/systemd/user` is in systemd's user search path, so nothing is written under `~/.config`.

## Usage

```
scripts/install --dry-run
scripts/install --restart
```

`--restart` reloads and restarts the systemd user service on Linux, or loads the
LaunchAgents on macOS, then waits until the daemon runs the new release and fails
if it does not. On Linux it skips the restart and prints the commands when there is
no `systemctl`, no user session, or the prefix is not `~/.local`.

The daemon unit is wanted by default.target. Run `systemctl --user reenable switchboard.service` once after upgrading from a graphical-session install. On a headless host, also run `loginctl enable-linger`.

The Waybar publisher is gone. If an older install left `switchboard-waybar.service`
or `$prefix/lib/switchboard/libswitchboard-waybar.so`, the installer warns; run
`systemctl --user disable --now switchboard-waybar.service` and remove both.

Options: `--dry-run`, `--prefix DIR`, `--from DIR`, `--revision R`, `--allow-dirty`,
`--keep N` (default 3), `--no-next`, `--restart`, `--rollback`, `--status`.
Tracked changes are refused without `--allow-dirty`.

Run from the main checkout, the script rebuilds `target/release`.
