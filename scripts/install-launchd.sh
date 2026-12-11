#!/usr/bin/env bash
# Install or remove the macOS LaunchAgents for the daemon and the menu-bar board.
#   install-launchd.sh [SWITCHBOARD_BINARY]   default: switchboard on PATH
#   install-launchd.sh --uninstall
set -euo pipefail
repo=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
agents=$HOME/Library/LaunchAgents
uid=$(id -u)
# Without a GUI login (only ssh), run the daemon in the user's Background session.
domain=gui/$uid
session=Aqua
if ! launchctl print "gui/$uid" >/dev/null 2>&1; then
  domain=user/$uid
  session=Background
fi

# bootout returns before launchd finishes removing the job; bootstrapping
# again too early fails with "Input/output error".
unload() {
  local d
  for d in "gui/$uid" "user/$uid"; do
    launchctl bootout "$d/$1" 2>/dev/null || true
    for _ in $(seq 50); do
      launchctl print "$d/$1" >/dev/null 2>&1 || break
      sleep 0.1
    done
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
[ -x "$bin" ] || { echo "no switchboard binary; run scripts/install or pass its path" >&2; exit 1; }
mkdir -p "$agents"
# launchd runs a small launcher that holds the privacy grants (see the comment in
# switchboard-launch.c). The grant pins the launcher's exact binary, so it is replaced only
# when its source changes: any other build of the same source, such as a release's after
# a local one, would void the grant while System Settings still shows it on.
support="$HOME/Library/Application Support/switchboard"
launcher=$support/switchboard-launch
mkdir -p "$support"
shipped=$repo/scripts/switchboard-launch
source=$repo/scripts/switchboard-launch.c
grant="grant it Accessibility in System Settings > Privacy & Security"
if [ -x "$launcher" ]; then
  grant="$grant; if an older switchboard-launch is listed, remove it with - and add this one again"
fi
if [ -x "$launcher" ] && cmp -s "$source" "$support/switchboard-launch.c"; then
  :
elif [ -x "$shipped" ]; then
  cp "$shipped" "$launcher.new"
  mv -f "$launcher.new" "$launcher"
  cp "$source" "$support/switchboard-launch.c"
  echo "installed $launcher; $grant"
else
  cc -O2 -o "$launcher" "$source"
  codesign --force --sign - --identifier com.switchboard.launch "$launcher"
  cp "$source" "$support/switchboard-launch.c"
  echo "built $launcher; $grant"
fi
# com.switchboard.keys is replaced by com.switchboard.ui, which registers the hotkeys itself.
unload com.switchboard.keys
rm -f "$agents/com.switchboard.keys.plist"
pairs=(switchboard:com.switchboard.daemon switchboard-ui:com.switchboard.ui)
if [ "$session" = Background ]; then
  pairs=(switchboard:com.switchboard.daemon)
  echo "no GUI login for uid $uid: the daemon runs in user/$uid; the menu-bar board needs a GUI login"
fi
for pair in "${pairs[@]}"; do
  example=${pair%%:*} label=${pair#*:}
  sed -e "s#/Users/YOU/Projects/switchboard/target/release/switchboard#$bin#" \
    -e "s#/Users/YOU/Library/Application Support/switchboard/switchboard-launch#$launcher#" -e "s#/Users/YOU#$HOME#" \
    -e "s#<string>Aqua</string>#<string>$session</string>#" \
    "$repo/examples/$example.plist" >| "$agents/$label.plist"
  plutil -lint -s "$agents/$label.plist"
  unload "$label"
  launchctl bootstrap "$domain" "$agents/$label.plist"
  echo "loaded $label from $agents/$label.plist"
done
echo "logs: ~/Library/Logs/switchboard.log and ~/Library/Logs/switchboard-ui.log"
echo "Accessibility belongs to $launcher, not to switchboard"
