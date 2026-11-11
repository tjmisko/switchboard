"""Raise check for macOS: put Finder in front, run `switchboard focus`, expect the
throwaway WezTerm GUI in front. Needs an unlocked desktop and a release build
(`cargo build --release --bins --examples`). Starts only its own processes. The
throwaway GUI has three agents in two mux windows, so the multi-window raise
(`SWITCHBOARD_FOCUS`, answered by `switchboard.lua`) is exercised too."""
import json
import os
import plistlib
from pathlib import Path
import shutil
import subprocess
import sys
import time

ROOT = Path(__file__).resolve().parent.parent
SWITCHBOARD = ROOT / "target/release/switchboard"
FRONT = ROOT / "target/release/examples/front"
WORK = Path.home() / ".cache/switchboard-wu2"
SOCKETS = Path.home() / ".local/share/wezterm"
ENV = {**os.environ, "SWITCHBOARD_RUNTIME_DIR": str(WORK / "rt"), "SWITCHBOARD_STATE_DIR": str(WORK / "state"),
       "SWITCHBOARD_LISTEN": "127.0.0.1:18790"}
procs = []


def run(*args, env=ENV):
    return subprocess.run(args, env=env, capture_output=True, text=True, timeout=10).stdout.strip()


def front():
    return int(run(FRONT))


def until(check, timeout):
    start = time.perf_counter()
    while time.perf_counter() - start < timeout:
        value = check()
        if value:
            return time.perf_counter() - start
        time.sleep(0.005)
    return None


def focused_pane(cli):
    clients = json.loads(run("wezterm", "cli", "list-clients", "--format", "json", env=cli))
    return clients[0]["focused_pane_id"] if clients else None


def targets():
    return json.loads(run(SWITCHBOARD, "list"))["targets"]


def screen_locked():
    registry = subprocess.run(["ioreg", "-n", "Root", "-d1", "-a"], capture_output=True, timeout=10).stdout
    return bool(plistlib.loads(registry).get("IOConsoleLocked"))


def main():
    if screen_locked():
        sys.exit("screen locked: an app cannot be raised over the lock screen; unlock and rerun")
    for tool in (SWITCHBOARD, FRONT):
        if not tool.exists():
            sys.exit(f"missing {tool}; run cargo build --release --bins --examples")
    shutil.rmtree(WORK, ignore_errors=True)
    for sub in ("rt", "state"):
        (WORK / sub).mkdir(parents=True)
    (WORK / "wez.lua").write_text(
        "local switchboard = dofile('%s')\nswitchboard.setup { bin = '%s' }\nreturn {}\n"
        % (ROOT / "integrations/wezterm/switchboard.lua", SWITCHBOARD))
    original = front()
    try:
        procs.append(subprocess.Popen([SWITCHBOARD], env=ENV, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL))
        agent = ["bash", "-c", "exec -a claude sleep 120"]
        gui = subprocess.Popen(["wezterm", "--config-file", str(WORK / "wez.lua"), "start",
                                "--always-new-process", "--"] + agent, env=ENV,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        procs.append(gui)
        socket = SOCKETS / f"gui-sock-{gui.pid}"
        if not until(socket.exists, 10):
            sys.exit("throwaway GUI never opened its socket")
        cli = {**ENV, "WEZTERM_UNIX_SOCKET": str(socket)}
        run("wezterm", "cli", "split-pane", "--right", "--", *agent, env=cli)
        run("wezterm", "cli", "spawn", "--new-window", "--", *agent, env=cli)
        mine = lambda: [t for t in targets() if t["tty"] in {p["tty"] for p in panes()}]
        panes = lambda: [{"tty": os.stat(p["tty_name"]).st_rdev, "id": p["pane_id"], "active": p["is_active"]}
                         for p in json.loads(run("wezterm", "cli", "list", "--format", "json", env=cli))]
        if not until(lambda: len(mine()) == 3, 10):
            sys.exit("daemon did not find all three fake agents")
        routed = lambda: sum(r["address"] == f"pid:{gui.pid}" for r in json.loads(run(SWITCHBOARD, "metrics"))["routes"]) == 3
        if not until(routed, 10):
            sys.exit("daemon did not route all three panes")
        failures = 0
        for target in mine() * 2:
            run("open", "-a", "Finder")
            time.sleep(0.4)
            start = time.perf_counter()
            reply = run(SWITCHBOARD, "focus", f"{target['pid']}:{target['starttime']}")
            dispatch = (time.perf_counter() - start) * 1000
            raised = until(lambda: front() == gui.pid, 2)
            pane = next(p["id"] for p in panes() if p["tty"] == target["tty"])
            switched = until(lambda: pane in [p["id"] for p in panes() if p["active"]] and focused_pane(cli) == pane, 2)
            active = [p["id"] for p in panes() if p["active"]]
            ok = reply == "ok" and raised is not None and switched is not None
            failures += not ok
            print(f"{'PASS' if ok else 'FAIL'} focus pid={target['pid']} reply={reply!r} "
                  f"dispatch={dispatch:.0f}ms raised={'%.0fms' % (raised * 1000) if raised is not None else 'never'} "
                  f"pane={pane} active_panes={active} focused_pane_id={focused_pane(cli)} front={front()} gui={gui.pid}")
        metrics = json.loads(run(SWITCHBOARD, "metrics"))
        verified = [s["verified_us"] for s in metrics["samples"] if s["verified_us"] is not None]
        print(f"metrics failures={metrics['failures']} verified={len(verified)}/{len(metrics['samples'])} "
              f"verified_ms={[round(v / 1000) for v in verified]}")
        failures += metrics["failures"]
        sys.exit(1 if failures else 0)
    finally:
        for proc in procs:
            proc.terminate()
        subprocess.run([FRONT, str(original)], capture_output=True)


main()
