import json
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import signal
import socket
import struct
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target/release/switchboard"


def command(*args, env=None):
    return subprocess.check_output(args, timeout=10, env=env)


def quantiles(values):
    values = sorted(values)
    if not values:
        return None
    return {name: round(values[min(len(values) - 1, int(q * len(values)))], 3)
            for name, q in [("p50_ms", .5), ("p95_ms", .95), ("p99_ms", .99)]}


events = []
events_lock = threading.Lock()


def read_events(stream):
    buffer = b""
    while True:
        try:
            chunk = stream.recv(4096)
        except OSError:
            return
        if not chunk:
            return
        buffer += chunk
        *lines, buffer = buffer.split(b"\n")
        now = time.perf_counter()
        with events_lock:
            for line in lines:
                name, _, payload = line.decode(errors="replace").partition(">>")
                if name == "activewindowv2":
                    events.append((now, "0x" + payload.split(",")[0]))


def wait_event(address, since, timeout=1.0):
    end = time.perf_counter() + timeout
    while time.perf_counter() < end:
        with events_lock:
            for at, seen in events:
                if at >= since and seen == address:
                    return at
        time.sleep(.002)
    return None


# Connect before any command so no focus event is missed.
hypr_events = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
hypr_events.connect(os.environ["XDG_RUNTIME_DIR"] + "/hypr/" + os.environ["HYPRLAND_INSTANCE_SIGNATURE"] + "/.socket2.sock")
threading.Thread(target=read_events, args=(hypr_events,), daemon=True).start()

before = json.loads(command("hyprctl", "-j", "activewindow"))
saved_env = dict(os.environ)
if before.get("class", "").lower().find("wezterm") >= 0:
    base = Path(os.environ.get("WEZTERM_UNIX_SOCKET", os.environ["XDG_RUNTIME_DIR"] + "/wezterm/gui-sock-unused")).parent
    saved_env["WEZTERM_UNIX_SOCKET"] = str(base / f'gui-sock-{before["pid"]}')
panes = json.loads(command("wezterm", "cli", "--no-auto-start", "list", "--format", "json", env=saved_env))
pane_before = next((p["pane_id"] for p in panes if p["is_active"] and f'[sbp:{p["pane_id"]}]' in before.get("title", "")), None)
with tempfile.TemporaryDirectory(prefix="switchboard-focus-") as tmp:
    env = dict(os.environ, SWITCHBOARD_RUNTIME_DIR=tmp + "/run", SWITCHBOARD_STATE_DIR=tmp + "/state", SWITCHBOARD_LISTEN="off")
    daemon = subprocess.Popen([str(BIN)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    try:
        deadline = time.monotonic() + 10
        while True:
            try:
                metrics = json.loads(subprocess.check_output([str(BIN), "metrics"], env=env, stderr=subprocess.DEVNULL))
                targets = json.loads(subprocess.check_output([str(BIN), "list"], env=env))["targets"]
                ttys = {route["tty"] for route in metrics.get("routes", [])}
                targets = [t for t in targets if t["tty"] in ttys]
                if metrics["route_count"] and targets:
                    break
            except (OSError, ValueError, subprocess.CalledProcessError):
                pass
            assert time.monotonic() < deadline, "navigation did not become ready"
            time.sleep(.05)
        print("routes:", metrics["routes"], flush=True)
        print("target pids:", [t["pid"] for t in targets], flush=True)
        addresses = {route["tty"]: route["address"] for route in metrics["routes"]}
        reply_latencies = []
        event_latencies = []
        missed = 0
        for i in range(12):
            target = targets[i % len(targets)]
            address = addresses[target["tty"]]
            start = time.perf_counter()
            result = subprocess.run([str(BIN), "focus", f'{target["pid"]}:{target["starttime"]}'], env=env, capture_output=True)
            replied = time.perf_counter()
            assert result.returncode == 0, result.stdout.decode() + result.stderr.decode()
            assert result.stdout == b"ok\n"
            reply_latencies.append((replied - start) * 1000)
            seen = wait_event(address, start)
            if seen is None:
                missed += 1
                continue
            event_latencies.append((seen - start) * 1000)
        time.sleep(.6)
        metrics = json.loads(subprocess.check_output([str(BIN), "metrics"], env=env))
        samples = metrics["samples"]
        verified = [s["verified_us"] / 1000 for s in samples if s["verified_us"] is not None]
        report = {"client_to_event": quantiles(event_latencies),
                  "client_to_reply": quantiles(reply_latencies),
                  "events_missed": missed,
                  "received_to_dispatch": quantiles([s["dispatch_us"] / 1000 for s in samples]),
                  "received_to_verified": quantiles(verified),
                  "superseded": metrics["superseded"],
                  "failures": metrics["failures"], "max_queue": metrics["max_queue"],
                  "targets": len(targets), "commands": len(samples)}
        live = json.loads(subprocess.check_output([str(BIN), "list"], env=env))["targets"]
        if len(live) == len(targets):
            pids = [t["pid"] for t in live]
            start_index = pids.index(samples[-1]["pid"])
            expected = [pids[(start_index + i + 1) % len(pids)] for i in range(8)]

            def flood():
                datagram = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
                datagram.setblocking(False)
                session = b"12345678-1234-1234-1234-123456789abc"
                record = struct.pack("<BBqBBB", 1, 3, int(time.time() * 1000), 0, 0, 0)
                record += struct.pack("<BH", 2, len(session)) + session + struct.pack("<BH", 3, 0)
                sent = 0
                for _ in range(2000):
                    try:
                        datagram.sendto(record, tmp + "/run/hooks.sock")
                        sent += 1
                    except BlockingIOError:
                        pass
                datagram.close()
                return sent

            def cycle():
                return subprocess.check_output([str(BIN), "next"], env=env)

            with ThreadPoolExecutor(max_workers=9) as pool:
                traffic = pool.submit(flood)
                steps = [pool.submit(cycle) for _ in range(8)]
                assert all(step.result() == b"ok\n" for step in steps)
                sent = traffic.result()
            time.sleep(.6)
            burst = json.loads(subprocess.check_output([str(BIN), "metrics"], env=env))
            assert [s["pid"] for s in burst["samples"][-8:]] == expected
            report["cycling_under_ingest"] = {"accepted_steps": 8, "hook_datagrams_sent": sent,
                "failures": burst["failures"], "superseded": burst["superseded"], "max_queue": burst["max_queue"],
                "received_to_dispatch": quantiles([s["dispatch_us"] / 1000 for s in burst["samples"][-8:]])}
        print(json.dumps(report, indent=2))
    finally:
        if daemon.poll() is None:
            daemon.send_signal(signal.SIGINT)
            daemon.wait(timeout=10)
        if daemon.returncode:
            print(daemon.stderr.read().decode())
        if pane_before is not None:
            command("wezterm", "cli", "--no-auto-start", "activate-pane", "--pane-id", str(pane_before), env=saved_env)
        if before.get("address"):
            result = subprocess.run(["hyprctl", "eval", 'hl.dispatch(hl.dsp.focus({window="address:' + before["address"] + '"}))'], capture_output=True)
            if result.returncode: print("restore:", result.stdout.decode(), result.stderr.decode())
