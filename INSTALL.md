# Install

## From a release

```sh
curl -fsSL https://raw.githubusercontent.com/tjmisko/switchboard/main/install.sh | sh
```

The same command works on Linux and macOS. It installs the latest release under
`~/.local`, starts the daemon (a systemd user service on Linux, LaunchAgents on
macOS) and checks that the new version is running. It then asks before adding
hooks to each agent config it finds. Without a terminal to ask on, it changes
nothing and prints the commands. `sh -s -- --yes` or `--no-hooks` answers for
you. Set `SWITCHBOARD_VERSION` for another release.

The macOS builds are unsigned and not notarized. `install.sh` downloads with
curl, which does not quarantine them. For a tarball downloaded in a browser,
run `xattr -d com.apple.quarantine switchboard-*-apple-darwin.tar.gz` before
extracting it.

`switchboard setup --check` reports what is and is not working afterwards.

## From a checkout

`scripts/install` builds, stages a versioned release, and flips a `current` link.
It runs on Linux and macOS. Without `--restart` it never touches the service
manager, except to read the running daemon in `--status`.

`install.sh` downloads a release and runs `scripts/install --from <archive> --restart`
from it, so a release and a checkout install the same way.

## Layout

Prefix defaults to `~/.local`. The base name is the `name=` line at the top of the script.

```
$prefix/share/switchboard/releases/<ver>/{switchboard,switchboard-hook,libswitchboard-waybar.so,switchboard.lua,switchboard.ts}
$prefix/share/switchboard/releases/<ver>/scripts/{install,install-hooks.sh}
$prefix/share/switchboard/releases/<ver>/examples/{claude-hooks.json,codex-hooks.json}
$prefix/share/switchboard/current -> releases/<ver>
$prefix/bin/{switchboard,switchboard-hook} -> $prefix/share/switchboard/current/<bin>
```

Linux adds:

```
$prefix/lib/switchboard/libswitchboard-waybar.so -> $prefix/share/switchboard/current/libswitchboard-waybar.so
$prefix/share/systemd/user/{switchboard.service,switchboard-waybar.service}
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

Options: `--dry-run`, `--prefix DIR`, `--from DIR`, `--revision R`, `--allow-dirty`,
`--keep N` (default 3), `--no-module`, `--no-next`, `--restart`, `--rollback`, `--status`.
Tracked changes are refused without `--allow-dirty`.
The waybar module is built only on Linux, when `waybar` is on PATH.

Run from the main checkout, the script rebuilds `target/release`.

## Rollback

`scripts/install --rollback --restart` flips to the most recently activated other
release and restarts the daemon. A second `--rollback` flips back.
