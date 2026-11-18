# Install

`scripts/install` builds, stages a versioned release, and flips a `current` link.
It never calls `systemctl` except `show` in `--status`.

## Layout

Prefix defaults to `~/.local`. The base name is the `name=` line at the top of the script.

```
$prefix/share/switchboard/releases/<ver>/{switchboard,switchboard-hook,libswitchboard-waybar.so,switchboard.lua,switchboard.ts}
$prefix/share/switchboard/releases/<ver>/scripts/install-hooks.sh
$prefix/share/switchboard/releases/<ver>/examples/{claude-hooks.json,codex-hooks.json}
$prefix/share/switchboard/current -> releases/<ver>
$prefix/bin/{switchboard,switchboard-hook} -> $prefix/share/switchboard/current/<bin>
$prefix/lib/switchboard/libswitchboard-waybar.so -> $prefix/share/switchboard/current/libswitchboard-waybar.so
$prefix/share/systemd/user/{switchboard.service,switchboard-waybar.service}
```

`<ver>` is `<Cargo version>+<git short sha>`, with `-dirty-<stamp>` for a dirty tree.
`switchboard --version` and `switchboard-hook --version` print `<bin> <ver>`.
`$prefix/share/systemd/user` is in systemd's user search path, so nothing is written under `~/.config`.

## Usage

```
scripts/install --dry-run
scripts/install
systemctl --user daemon-reload
systemctl --user restart switchboard.service switchboard-waybar.service
```

The daemon unit is wanted by default.target. Run `systemctl --user reenable switchboard.service` once after upgrading from a graphical-session install. On a headless host, also run `loginctl enable-linger`.

Options: `--dry-run`, `--prefix DIR`, `--from DIR`, `--revision R`, `--allow-dirty`,
`--keep N` (default 3), `--no-module`, `--rollback`, `--status`. Tracked changes are refused without `--allow-dirty`.
The waybar module is built only when `waybar` is on PATH.

Run from the main checkout, the script rebuilds `target/release`.

## Rollback

`scripts/install --rollback` flips to the most recently activated other release.
A second `--rollback` flips back. Restart the services afterwards.

## Dev tools

Dev tools still use `target/release` on purpose: `scripts/verify-focus.py`,
`scripts/build-waybar-circles.py` and the README command block.
