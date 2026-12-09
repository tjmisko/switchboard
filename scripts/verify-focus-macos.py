"""Raise check for macOS: put Finder in front, run `switchboard focus`, expect the
throwaway WezTerm GUI in front. Needs an unlocked desktop and a release build
(`cargo build --release --bins --examples`). Starts only its own processes. The
throwaway GUI has three agents in two mux windows, so the multi-window raise
(`SWITCHBOARD_FOCUS`, answered by `switchboard.lua`) is exercised too."""
import argparse
import json
import os
import plistlib
from pathlib import Path
import random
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


def write_wezterm_config(marked_titles):
    titles = ("local wezterm = require 'wezterm'\nwezterm.on('format-window-title', function(tab) "
              "return switchboard.format_window_title(tab.active_pane.title, tab) end)\n") if marked_titles else ""
    (WORK / "wez.lua").write_text(
        "local switchboard = dofile('%s')\nswitchboard.setup { bin = '%s' }\n%sreturn {}\n"
        % (ROOT / "integrations/wezterm/switchboard.lua", SWITCHBOARD, titles))


def percentile(values, p):
    ordered = sorted(values)
    if not ordered:
        return None
    rank = min(max(-(-p * len(ordered) // 100), 1), len(ordered))
    return ordered[rank - 1]


def focus_latency(level):
    return json.loads(run(SWITCHBOARD, "metrics"))["focus_latency"][level]


def arrival_ms(level, before, timeout):
    end = time.perf_counter() + timeout
    while time.perf_counter() < end:
        seen = focus_latency(level)
        if seen["changes"] > before:
            return seen["last_at_ms"]
        time.sleep(0.02)
    return None


def measure(name, level, triggers, rounds):
    delays, after_trigger, trigger_ms, missed = [], [], [], 0
    for i in range(rounds):
        time.sleep(random.uniform(0.3, 1.1))
        before = focus_latency(level)["changes"]
        start = time.time()
        triggers[i % len(triggers)]()
        returned = time.time()
        trigger_ms.append((returned - start) * 1000)
        landed = arrival_ms(level, before, 3)
        if landed is None:
            missed += 1
            continue
        delays.append(landed - start * 1000)
        after_trigger.append(landed - returned * 1000)
    fmt = lambda v: "n/a" if v is None else "%.0fms" % v
    # The focus change lands somewhere inside the trigger, so the two delays bound the real one.
    print(f"latency {name}: n={len(delays)} p50={fmt(percentile(delays, 50))} p95={fmt(percentile(delays, 95))} "
          f"max={fmt(max(delays, default=None))} missed={missed} trigger_p50={fmt(percentile(trigger_ms, 50))} "
          f"after_trigger_p50={fmt(percentile(after_trigger, 50))} "
          f"after_trigger_p95={fmt(percentile(after_trigger, 95))}")
    return 0 if delays else 1


def raise_window(pid, window_id):
    marker = f"[sbw:{pid}:{window_id}]"
    script = (f'tell application "System Events" to tell (first process whose unix id is {pid}) to '
              f'perform action "AXRaise" of (first window whose name contains "{marker}")')
    subprocess.run(["osascript", "-e", script], capture_output=True, timeout=10)


def latency(gui, panes_json, cli, rounds):
    finder = int(run("pgrep", "-x", "Finder").split()[0])
    apps = [lambda: run(FRONT, str(finder)), lambda: run(FRONT, str(gui.pid))]
    run(FRONT, str(gui.pid))
    time.sleep(0.6)
    missed = measure("app switch", "window", apps, rounds)
    # Window markers in titles tell the GUI's windows apart; WezTerm reloads the config on write.
    write_wezterm_config(marked_titles=True)
    windows = {p["window_id"] for p in panes_json()}
    titles = lambda: run("osascript", "-e", 'tell application "System Events" to get name of every window of '
                         f'(first process whose unix id is {gui.pid})')
    if not until(lambda: titles().count("[sbw:") >= len(windows), 10):
        print("latency window switch: window titles never carried a marker")
        missed += 1
    run(FRONT, str(gui.pid))
    order = sorted(windows)
    # The first round must move focus, so it starts from the window raised last.
    raise_window(gui.pid, order[-1])
    time.sleep(0.6)
    missed += measure("window switch", "window", [lambda w=w: raise_window(gui.pid, w) for w in order], rounds)
    by_window = {}
    for p in panes_json():
        by_window.setdefault(p["window_id"], []).append(p)
    split_window, split = next((w, ps) for w, ps in by_window.items() if len(ps) > 1)
    raise_window(gui.pid, split_window)
    time.sleep(2.5)
    split = [p["pane_id"] for p in sorted(split, key=lambda p: p["is_active"])]
    activate = lambda pane: run("wezterm", "cli", "activate-pane", "--pane-id", str(pane), env=cli)
    missed += measure("pane switch", "pane", [lambda p=p: activate(p) for p in split], rounds)
    daemon = json.loads(run(SWITCHBOARD, "metrics"))["focus_latency"]
    for level in ("window", "pane"):
        bound = daemon[level]
        print(f"daemon bound {level}: changes={bound['changes']} samples={bound['samples']} "
              f"p50_us={bound['p50_us']} p95_us={bound['p95_us']} max_us={bound['max_us']}")
    return missed


def screen_locked():
    registry = subprocess.run(["ioreg", "-n", "Root", "-d1", "-a"], capture_output=True, timeout=10).stdout
    return bool(plistlib.loads(registry).get("IOConsoleLocked"))


def main():
    parser = argparse.ArgumentParser(description="Also measures focus latency: switches apps, windows (AXRaise) "
                                     "and panes (wezterm cli activate-pane) without a dispatch and prints the "
                                     "p50/p95 delay to the switch's arrival in `switchboard metrics`. A run fails "
                                     "on a level only when none of its switches arrived.")
    parser.add_argument("--rounds", type=int, default=20, help="focus changes per latency measurement")
    args = parser.parse_args()
    if screen_locked():
        sys.exit("screen locked: an app cannot be raised over the lock screen; unlock and rerun")
    for tool in (SWITCHBOARD, FRONT):
        if not tool.exists():
            sys.exit(f"missing {tool}; run cargo build --release --bins --examples")
    shutil.rmtree(WORK, ignore_errors=True)
    for sub in ("rt", "state"):
        (WORK / sub).mkdir(parents=True)
    write_wezterm_config(marked_titles=False)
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
        time.sleep(1.5)
        raw_panes = lambda: json.loads(run("wezterm", "cli", "list", "--format", "json", env=cli))
        failures += latency(gui, raw_panes, cli, args.rounds)
        sys.exit(1 if failures else 0)
    finally:
        for proc in procs:
            proc.terminate()
        subprocess.run([FRONT, str(original)], capture_output=True)


main()
