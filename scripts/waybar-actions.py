import json
import html
import os
from pathlib import Path
import subprocess
import sys
import time

BIN = Path(os.environ.get("SWITCHBOARD_BIN", Path.home() / ".local/bin/switchboard"))
runtime = Path(os.environ.get("SWITCHBOARD_RUNTIME_DIR", os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}") + "/switchboard"))
live = json.loads((runtime / "live.json").read_text())
rows = live["targets"]
unattached = live.get("unattached_readers", [])


def age(since):
    seconds = max(0, int(time.time() - since / 1000))
    if seconds < 60:
        return f"{seconds}s"
    if seconds < 3600:
        return f"{seconds // 60}m"
    return f"{seconds // 3600}h"


def reader_line(reader, lead):
    mark, colour = ("*", "#fab387") if reader.get("focused", False) else (".", "#2a2a3d")
    return f'<span foreground="{colour}">{mark}</span>{lead}<span foreground="#cba6f7">{html.escape(str(reader.get("name", "")))}</span>  <span alpha="45%">pid {reader["pid"]}  {age(reader.get("since", 0))}</span>'


if sys.argv[1:] == ["picker"]:
    if not rows and not unattached:
        raise SystemExit(0)
    frames = json.loads((runtime / "display.json").read_text()).get("sessions", [])
    labels = [frames[i].get("label", row.get("project", "")) if i < len(frames) and frames[i].get("key") == f'boot:{row["boot"]}:pid:{row["pid"]}:start:{row["starttime"]}' else row.get("project", "") for i, row in enumerate(rows)]
    width = max(map(len, labels), default=0)
    choices = []
    actions = []
    for row, label in zip(rows, labels):
        focused = row.get("focused", False)
        mark, colour = ("*", "#fab387") if focused else (".", "#2a2a3d")
        cwd = row.get("cwd") or ""
        if cwd.startswith(str(Path.home()) + "/"):
            cwd = "~" + cwd[len(str(Path.home())):]
        workspace = str(row.get("workspace", "")).ljust(6)
        choices.append(f'<span foreground="{colour}">{mark}</span> <span foreground="#89b4fa">{html.escape(workspace)}</span>{html.escape(label.ljust(width))}  <span alpha="45%">{html.escape(cwd)}</span>')
        actions.append(["focus", f'boot:{row["boot"]}:pid:{row["pid"]}:start:{row["starttime"]}'])
        for reader in row.get("readers", []):
            choices.append(reader_line(reader, "     \u21b3 "))
            actions.append(["focus-reader", str(reader["pid"])])
    for reader in unattached:
        choices.append(reader_line(reader, " "))
        actions.append(["focus-reader", str(reader["pid"])])
    result = subprocess.run(["rofi", "-dmenu", "-i", "-format", "i", "-markup-rows", "-p", "claude"], input="\n".join(choices), text=True, capture_output=True)
    chosen = result.stdout.strip()
    if result.returncode == 0 and chosen.isdigit() and int(chosen) < len(actions):
        subprocess.run([str(BIN), *actions[int(chosen)]], check=True)
elif len(sys.argv) == 3 and sys.argv[1] == "rename":
    row = rows[int(sys.argv[2])]
    cwd = row.get("cwd")
    if not cwd:
        raise SystemExit("No project path for this session")
    resolved = subprocess.run([str(BIN), "names", "path"], capture_output=True, text=True)
    where = resolved.stdout.strip()
    if resolved.returncode != 0 or not os.path.isabs(where):
        raise SystemExit(f"cannot resolve projects.json: {resolved.stderr.strip() or where}")
    config = Path(where).resolve()
    data = json.loads(config.read_text()) if config.exists() else {"projects": {}}
    rules = data.setdefault("projects", {})
    matching = [key for key in rules if cwd == key or cwd.startswith(key.rstrip("/") + "/")]
    key = max(matching, key=len) if matching else cwd.split("/.worktrees/", 1)[0]
    current = rules.get(key, {}).get("canonical", row.get("project", ""))
    result = subprocess.run(["rofi", "-dmenu", "-p", f"project alias for {Path(cwd).name}", "-filter", current], input="", text=True, capture_output=True)
    name = result.stdout.strip() if result.returncode == 0 else None
    if name:
        rules.setdefault(key, {})["canonical"] = name
        config.parent.mkdir(parents=True, exist_ok=True)
        temp = config.with_suffix(".next")
        temp.write_text(json.dumps(data, indent=2) + "\n")
        temp.replace(config)
else:
    raise SystemExit("waybar-actions.py picker | rename SLOT")
