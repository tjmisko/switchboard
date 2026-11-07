import json
import html
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parent.parent
BIN = Path(os.environ.get("SWITCHBOARD_BIN", ROOT / "target/release/switchboard"))
runtime = Path(os.environ.get("SWITCHBOARD_RUNTIME_DIR", os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}") + "/switchboard"))
rows = json.loads((runtime / "live.json").read_text())["targets"]


if sys.argv[1:] == ["picker"]:
    if not rows:
        raise SystemExit(0)
    frames = json.loads((runtime / "display.json").read_text()).get("sessions", [])
    labels = [frames[i].get("label", row.get("project", "")) if i < len(frames) and frames[i].get("key") == f'boot:{row["boot"]}:pid:{row["pid"]}:start:{row["starttime"]}' else row.get("project", "") for i, row in enumerate(rows)]
    width = max(map(len, labels))
    choices = []
    for row, label in zip(rows, labels):
        focused = row.get("focused", False)
        mark, colour = ("*", "#fab387") if focused else (".", "#2a2a3d")
        cwd = row.get("cwd") or ""
        if cwd.startswith(str(Path.home()) + "/"):
            cwd = "~" + cwd[len(str(Path.home())):]
        workspace = str(row.get("workspace", "")).ljust(6)
        choices.append(f'<span foreground="{colour}">{mark}</span> <span foreground="#89b4fa">{html.escape(workspace)}</span>{html.escape(label.ljust(width))}  <span alpha="45%">{html.escape(cwd)}</span>')
    result = subprocess.run(["rofi", "-dmenu", "-i", "-format", "i", "-markup-rows", "-p", "claude"], input="\n".join(choices), text=True, capture_output=True)
    chosen = result.stdout.strip()
    if result.returncode == 0 and chosen.isdigit() and int(chosen) < len(rows):
        row = rows[int(chosen)]
        selector = f'boot:{row["boot"]}:pid:{row["pid"]}:start:{row["starttime"]}'
        subprocess.run([str(BIN), "focus", selector], check=True)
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
