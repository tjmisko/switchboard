import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import signal
import select
import subprocess
import time

ROOT = Path(__file__).resolve().parent.parent
LINUX = Path.home() / "dotfiles/wayland/.config"
BIN = Path.home() / ".local/bin/switchboard"
OLD_SERVICES = ["switchboard-waybar.service", "switchboard-waybar-publisher.service"]
NEW_SERVICES = ["switchboard.service", "switchboard-waybar.service"]


def digest(data):
    return hashlib.sha256(data).hexdigest()


def jsonc(text):
    out, i, quoted, escaped = [], 0, False, False
    while i < len(text):
        c = text[i]
        if quoted:
            out.append(c)
            if escaped:
                escaped = False
            elif c == "\\":
                escaped = True
            elif c == '"':
                quoted = False
        elif c == '"':
            quoted = True
            out.append(c)
        elif text[i:i+2] == "//":
            i = text.find("\n", i)
            if i < 0:
                break
            continue
        elif text[i:i+2] == "/*":
            i = text.index("*/", i+2) + 2
            continue
        else:
            out.append(c)
        i += 1
    return json.loads("".join(out))


def object_end(text, start):
    depth, quoted, escaped, comment = 0, False, False, False
    i = start
    while i < len(text):
        c = text[i]
        if comment:
            if c == "\n":
                comment = False
        elif quoted:
            if escaped:
                escaped = False
            elif c == "\\":
                escaped = True
            elif c == '"':
                quoted = False
        elif c == '"':
            quoted = True
        elif text[i:i+2] == "//":
            comment = True
        elif text[i:i+2] == "/*":
            i = text.index("*/", i+2) + 1
        elif c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
            if depth == 0:
                return i + 1
        i += 1
    raise ValueError("Unterminated JSONC object")


def string_field(text, key, value):
    pattern = r'("' + re.escape(key) + r'"\s*:\s*)"(?:\\.|[^"\\])*"'
    result, count = re.subn(pattern, lambda m: m[1] + json.dumps(value), text)
    if count != 1:
        raise ValueError(f"Expected one {key} field, found {count}")
    return result


def prepare(output):
    output.mkdir(parents=True, exist_ok=True)
    files = []

    def stage(destination, text):
        destination = Path(destination)
        if destination.suffix == ".jsonc":
            jsonc(text)
        old = destination.read_bytes() if destination.exists() else None
        name = f"{len(files):02d}-{destination.name}"
        (output / name).write_text(text)
        if old is not None:
            (output / (name + ".before")).write_bytes(old)
        files.append({"destination": str(destination), "file": name, "before": digest(old) if old is not None else None, "after": digest(text.encode())})

    runtime = Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")) / "switchboard"
    actions = "python3 " + shlex.quote(str(ROOT / "scripts/waybar-actions.py"))
    ctl = shlex.quote(str(BIN))
    native = {"ctl": str(BIN), "data_file": str(runtime / "waybar-circles.ini"), "on-scroll-up": ctl + " prev", "on-scroll-down": ctl + " next", "on-click-right": actions + " picker"}

    def top(text):
        match = re.search(r'"cffi/switchboard"\s*:\s*\{', text)
        if match:
            start = text.index("{", match.start())
            end = object_end(text, start)
            block = text[start:end]
            for key, value in native.items():
                if re.search('"' + re.escape(key) + '"\\s*:', block):
                    block = string_field(block, key, value)
                else:
                    block = block[:-1].rstrip() + ",\n      " + json.dumps(key) + ": " + json.dumps(value) + "\n    }"
            return text[:start] + block + text[end:]
        match = re.search(r'"modules-right"\s*:\s*\[', text)
        if not match:
            raise ValueError("Top bar modules-right not found")
        end = text.index("]", match.end())
        content = text[match.end():end]
        text = text[:end] + (", " if content.strip() else "") + '"cffi/switchboard"' + text[end:]
        module = dict(native, module_path=str(Path.home() / ".local/lib/switchboard/libswitchboard-waybar.so"), tooltip=True)
        return re.sub(r'("name"\s*:\s*"top"\s*,)', lambda m: m[1] + '\n    "cffi/switchboard": ' + json.dumps(module, indent=2).replace("\n", "\n    ") + ",", text, count=1)

    def bottom(text):
        for index in range(10):
            match = re.search(r'"custom/claude-' + str(index) + r'"\s*:\s*\{', text)
            if not match:
                raise ValueError(f"Missing bottom slot {index}")
            start = text.index("{", match.start()); end = object_end(text, start)
            block = text[start:end]
            values = {"exec": f"exec {ctl} waybar slot {index}", "on-click": f"{ctl} waybar focus {index}",
                "on-scroll-up": ctl + " prev", "on-scroll-down": ctl + " next", "on-click-right": actions + " picker", "on-click-middle": actions + f" rename {index}"}
            for key, value in values.items():
                block = string_field(block, key, value)
            text = text[:start] + block + text[end:]
        return text

    stage(LINUX / "waybar/config.jsonc", top((LINUX / "waybar/config.jsonc").read_text()))
    stage(LINUX / "waybar/claude.switchboard.jsonc", bottom((LINUX / "waybar/claude.jsonc").read_text()))
    stage(LINUX / "waybar/config.switchboard-combined.jsonc", bottom(top((LINUX / "waybar/config.switchboard-combined.jsonc").read_text())))
    hypr = (LINUX / "hypr/hyprland.lua").read_text()
    old = str(Path.home() / ".local/bin/switchboard-ctl")
    for command, replacement in [("cycle prev", "prev"), ("cycle next", "next"), ("attention", "attention"), ("display mode toggle", "display mode toggle")]:
        hypr = hypr.replace(old + " " + command, str(BIN) + " " + replacement)
    hypr = hypr.replace('hl.dsp.exec_cmd("~/.config/scripts/claude-picker")', 'hl.dsp.exec_cmd(' + json.dumps(actions + " picker") + ')')
    restart = '    hl.exec_cmd("systemctl --user restart --no-block switchboard.service switchboard-waybar.service")'
    if restart not in hypr:
        anchor = '    hl.exec_cmd("systemctl --user restart --no-block switchboard.service")'
        if anchor not in hypr:
            raise ValueError("Cannot locate service autostart")
        hypr = hypr.replace(anchor, anchor + "\n" + restart)
    stage(LINUX / "hypr/hyprland.lua", hypr)
    helper = LINUX.parent.parent / "common/.config/scripts/hypr-float-center"
    if helper.exists():
        text = helper.read_text().replace("/switchboard/bottom-waybar.ready", "/switchboard/waybar.ready").replace("/switchboard/bottom-waybar.pid", "/switchboard/waybar.ready")
        for command in ["reconcile-attached", "reconcile"]:
            text = text.replace('"$HOME/.local/bin/switchboard-ctl" bottombar ' + command, shlex.quote(str(BIN)) + " waybar refresh")
        stage(helper, text)
    units = LINUX / "systemd/user"
    stage(units / "switchboard.service", f"[Unit]\nDescription=switchboard agent store and dashboard\nPartOf=graphical-session.target\n\n[Service]\nExecStart={BIN}\nEnvironment=XDG_RUNTIME_DIR=%t\nRestart=on-failure\nRestartSec=2\nUMask=0077\n\n[Install]\nWantedBy=graphical-session.target\n")
    stage(units / "switchboard-waybar.service", f"[Unit]\nDescription=switchboard live Waybar publisher\nPartOf=graphical-session.target\nWants=switchboard.service\nAfter=switchboard.service\n\n[Service]\nExecStart={BIN} waybar serve\nEnvironment=XDG_RUNTIME_DIR=%t\nRestart=on-failure\nRestartSec=2\nUMask=0077\n\n[Install]\nWantedBy=graphical-session.target\n")
    plan = {"files": files, "links": []}
    user_units = Path.home() / ".config/systemd/user"
    for unit in NEW_SERVICES:
        destination = user_units / unit
        if destination.exists() and not destination.is_symlink():
            raise ValueError(f"Unit is not a managed symlink: {destination}")
        plan["links"].append({"destination": str(destination), "target": str(units / unit), "before": os.readlink(destination) if destination.is_symlink() else None})
    (output / "plan.json").write_text(json.dumps(plan, indent=2) + "\n")
    print(output)


def systemctl(*args, check=True):
    return subprocess.run(["systemctl", "--user", *args], text=True, capture_output=True, check=check)


def restart_waybar():
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit():
            continue
        try:
            if entry.stat().st_uid != os.getuid() or (entry / "comm").read_text().strip() != "waybar":
                continue
            fd = os.pidfd_open(int(entry.name))
            signal.pidfd_send_signal(fd, signal.SIGTERM)
            if not select.select([fd], [], [], 5)[0]:
                raise RuntimeError(f"Waybar {entry.name} did not stop")
            os.close(fd)
        except (OSError, ProcessLookupError):
            pass
    time.sleep(.3)
    config = Path.home() / ".config/waybar"
    args = ["waybar"]
    if (config / ".switchboard-combined-v1").exists():
        args += ["-c", str(config / "config.switchboard-combined.jsonc")]
    log = ROOT / "artifacts/waybar-cutover/waybar.log"
    log.parent.mkdir(parents=True, exist_ok=True)
    with log.open("ab") as output:
        return subprocess.Popen(args, stdout=output, stderr=output, start_new_session=True)


def rollback(directory):
    plan = json.loads((directory / "plan.json").read_text())
    if not (directory / "services.json").exists():
        raise ValueError("No service snapshot for rollback")
    services = json.loads((directory / "services.json").read_text())
    systemctl("disable", "--now", *NEW_SERVICES, check=False)
    for item in plan["files"]:
        destination = Path(item["destination"])
        if destination.exists() and digest(destination.read_bytes()) not in (item["after"], item["before"]):
            raise ValueError(f"Concurrent edit needs manual recovery: {destination}")
        if item["before"] is None:
            destination.unlink(missing_ok=True)
        else:
            destination.write_bytes((directory / (item["file"] + ".before")).read_bytes())
    for link in plan["links"]:
        path = Path(link["destination"])
        if path.is_symlink() and os.readlink(path) == link["target"]:
            path.unlink()
        if link["before"] is not None:
            path.symlink_to(link["before"])
    systemctl("daemon-reload")
    for unit, state in services.items():
        if state["enabled"]:
            systemctl("enable", unit)
        if state["active"]:
            systemctl("start", unit)
    restart_waybar()
    print("Restored configuration and service state")


def apply(directory):
    plan = json.loads((directory / "plan.json").read_text())
    if not BIN.is_file():
        raise ValueError("Run scripts/install first")
    for item in plan["files"]:
        destination = Path(item["destination"])
        current = digest(destination.read_bytes()) if destination.exists() else None
        if current != item["before"] or digest((directory / item["file"]).read_bytes()) != item["after"]:
            raise ValueError(f"Configuration changed since preparation: {destination}")
        if destination.name == "config.jsonc":
            bars = jsonc((directory / item["file"]).read_text())
            module = next(bar for bar in bars if bar.get("name") == "top")["cffi/switchboard"]["module_path"]
            if not Path(module).is_file():
                raise ValueError(f"Native Waybar module missing: {module}")
    states = {unit: {"active": systemctl("is-active", "--quiet", unit, check=False).returncode == 0,
        "enabled": systemctl("is-enabled", "--quiet", unit, check=False).returncode == 0} for unit in OLD_SERVICES + NEW_SERVICES}
    (directory / "services.json").write_text(json.dumps(states, indent=2))
    try:
        for unit in OLD_SERVICES:
            systemctl("disable", "--now", unit, check=False)
        for item in plan["files"]:
            path = Path(item["destination"]); path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes((directory / item["file"]).read_bytes())
        for link in plan["links"]:
            destination = Path(link["destination"])
            if destination.is_symlink():
                destination.unlink()
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.symlink_to(link["target"])
        systemctl("daemon-reload")
        systemctl("enable", "--now", NEW_SERVICES[0])
        desktop = restart_waybar()
        systemctl("enable", "--now", NEW_SERVICES[1])
        subprocess.run(["hyprctl", "reload"], check=True, capture_output=True)
        runtime = Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}")) / "switchboard"
        for _ in range(100):
            try:
                frame = json.loads((runtime / "display.json").read_text())
                if frame["connected"] and desktop.poll() is None and all(systemctl("is-active", "--quiet", unit, check=False).returncode == 0 for unit in NEW_SERVICES) and all(systemctl("is-active", "--quiet", unit, check=False).returncode != 0 for unit in OLD_SERVICES):
                    print(json.dumps({"active_services": NEW_SERVICES, "mode":frame["mode"], "sessions":len(frame["sessions"]), "rollback":str(directory)}, indent=2))
                    return
            except (OSError, ValueError, KeyError):
                pass
            time.sleep(.1)
        raise RuntimeError("Cutover verification timed out")
    except Exception:
        rollback(directory)
        raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("operation", choices=["prepare", "apply", "rollback"])
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    globals()[args.operation](args.directory.resolve())
