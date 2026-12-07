#!/usr/bin/env bash
# Install switchboard hooks for one provider without removing other hooks.
#   install-hooks.sh claude [settings.json]
#   install-hooks.sh codex  [hooks.json]
#   install-hooks.sh pi     [extensions dir]
#   install-hooks.sh wezterm
set -euo pipefail
repo=$(CDPATH= cd "$(dirname "$0")/.." && pwd)
prefix=${SWITCHBOARD_PREFIX:-$HOME/.local}
if [ "${1:-}" = wezterm ]; then
  # pcall keeps wezterm.lua loading after switchboard is uninstalled; titles then pass through.
  echo "add to wezterm.lua; this script does not edit it:"
  echo "local ok, switchboard = pcall(dofile, '$prefix/share/switchboard/current/switchboard.lua')"
  echo "if ok then switchboard.setup { bin = '${SWITCHBOARD_BIN:-$prefix/bin/switchboard}' } else switchboard = { format_window_title = function(title) return title end } end"
  echo "then return switchboard.format_window_title(tab.active_pane.title, tab) from format-window-title"
  exit 0
fi
bin=${SWITCHBOARD_HOOK:-${SWITCHBOARD_HOOK_BIN:-$prefix/bin/switchboard-hook}}
[ -x "$bin" ] || { echo "missing $bin; run scripts/install" >&2; exit 1; }

provider=${1:-}
case $provider in
claude) target=${2:-$HOME/.claude/settings.json} ;;
codex) target=${2:-$HOME/.codex/hooks.json} ;;
pi)
  dir=${2:-$HOME/.pi/agent/extensions}
  ext=$prefix/share/switchboard/current/switchboard.ts
  [ -f "$ext" ] || { echo "missing $ext; run scripts/install" >&2; exit 1; }
  ln -sfn "$ext" "$dir/switchboard.ts"
  echo "linked $dir/switchboard.ts; run /reload in open Pi sessions"
  exit 0
  ;;
*) echo "usage: $0 claude|codex|pi|wezterm [target]" >&2; exit 2 ;;
esac

cp "$target" "$target.pre-switchboard-hooks"
add=$(sed "s#\"switchboard-hook #\"$bin #" "$repo/examples/$provider-hooks.json")
out=$(jq --argjson add "$add" '
  reduce ($add.hooks | to_entries[]) as $e (.;
    .hooks[$e.key] = ((.hooks[$e.key] // [])
      | map(select(tostring | contains("switchboard-hook") | not))) + $e.value)
' "$target")
printf '%s\n' "$out" >| "$target"
echo "installed into $target; backup at $target.pre-switchboard-hooks"
if [ "$provider" = codex ]; then
  echo "trust the new handlers with /hooks in Codex; untrusted handlers do not run"
fi
