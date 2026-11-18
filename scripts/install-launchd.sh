#!/usr/bin/env bash
# Install or remove the macOS LaunchAgents for the daemon and the menu-bar board.
#   install-launchd.sh [SWITCHBOARD_BINARY]   default: switchboard on PATH
#   install-launchd.sh --uninstall
set -euo pipefail
repo=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
agents=$HOME/Library/LaunchAgents
domain=gui/$(id -u)

# bootout returns before launchd finishes removing the job; bootstrapping
# again too early fails with "Input/output error".
unload() {
  launchctl bootout "$domain/$1" 2>/dev/null || true
  for _ in $(seq 50); do
    launchctl print "$domain/$1" >/dev/null 2>&1 || return 0
    sleep 0.1
  done
}

if [ "${1:-}" = --uninstall ]; then
  for label in com.switchboard.daemon com.switchboard.ui com.switchboard.keys; do
    unload "$label"
    rm -f "$agents/$label.plist"
  done
  echo "removed com.switchboard.daemon, com.switchboard.ui and com.switchboard.keys"
  exit 0
fi

bin=${1:-$(command -v switchboard || true)}
[ -x "$bin" ] || { echo "no switchboard binary; run cargo install --path . or pass its path" >&2; exit 1; }
mkdir -p "$agents"
# launchd runs a small launcher that holds the privacy grants (see the comment in
# switchboard-launch.c). It is rebuilt only when its source changes, so a rebuilt switchboard
# keeps the grant.
support="$HOME/Library/Application Support/switchboard"
launcher=$support/switchboard-launch
mkdir -p "$support"
shipped=$repo/scripts/switchboard-launch
if [ -x "$shipped" ]; then
  if ! cmp -s "$shipped" "$launcher"; then
    cp "$shipped" "$launcher.new"
    mv -f "$launcher.new" "$launcher"
    cp "$repo/scripts/switchboard-launch.c" "$support/switchboard-launch.c"
    echo "installed $launcher; grant it Accessibility in System Settings > Privacy & Security"
  fi
elif ! cmp -s "$repo/scripts/switchboard-launch.c" "$support/switchboard-launch.c" || [ ! -x "$launcher" ]; then
  cc -O2 -o "$launcher" "$repo/scripts/switchboard-launch.c"
  codesign --force --sign - --identifier com.switchboard.launch "$launcher"
  cp "$repo/scripts/switchboard-launch.c" "$support/switchboard-launch.c"
  echo "built $launcher; grant it Accessibility in System Settings > Privacy & Security"
fi
# com.switchboard.keys is replaced by com.switchboard.ui, which registers the hotkeys itself.
unload com.switchboard.keys
rm -f "$agents/com.switchboard.keys.plist"
for pair in switchboard:com.switchboard.daemon switchboard-ui:com.switchboard.ui; do
  example=${pair%%:*} label=${pair#*:}
  sed -e "s#/Users/YOU/Projects/switchboard/target/release/switchboard#$bin#" \
    -e "s#/Users/YOU/Library/Application Support/switchboard/switchboard-launch#$launcher#" -e "s#/Users/YOU#$HOME#" \
    "$repo/examples/$example.plist" >| "$agents/$label.plist"
  plutil -lint -s "$agents/$label.plist"
  unload "$label"
  launchctl bootstrap "$domain" "$agents/$label.plist"
  echo "loaded $label from $agents/$label.plist"
done
echo "logs: ~/Library/Logs/switchboard.log and ~/Library/Logs/switchboard-ui.log"
echo "Accessibility belongs to $launcher, not to switchboard"
