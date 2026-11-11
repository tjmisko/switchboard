#!/usr/bin/env bash
# Install or remove the macOS LaunchAgents for the daemon and the hotkeys.
#   install-launchd.sh [SWITCHBOARD_BINARY]   default: switchboard on PATH
#   install-launchd.sh --uninstall
set -euo pipefail
repo=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
agents=$HOME/Library/LaunchAgents
domain=gui/$(id -u)

if [ "${1:-}" = --uninstall ]; then
  for label in com.switchboard.daemon com.switchboard.keys; do
    launchctl bootout "$domain/$label" 2>/dev/null || true
    rm -f "$agents/$label.plist"
  done
  echo "removed com.switchboard.daemon and com.switchboard.keys"
  exit 0
fi

bin=${1:-$(command -v switchboard || true)}
[ -x "$bin" ] || { echo "no switchboard binary; run cargo install --path . or pass its path" >&2; exit 1; }
mkdir -p "$agents"
for pair in switchboard:com.switchboard.daemon switchboard-keys:com.switchboard.keys; do
  example=${pair%%:*} label=${pair#*:}
  sed -e "s#/Users/YOU/Projects/switchboard/target/release/switchboard#$bin#" -e "s#/Users/YOU#$HOME#" \
    "$repo/examples/$example.plist" >| "$agents/$label.plist"
  plutil -lint -s "$agents/$label.plist"
  launchctl bootout "$domain/$label" 2>/dev/null || true
  launchctl bootstrap "$domain" "$agents/$label.plist"
  echo "loaded $label from $agents/$label.plist"
done
echo "logs: ~/Library/Logs/switchboard.log and ~/Library/Logs/switchboard-keys.log"
