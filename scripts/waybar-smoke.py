import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target/debug/switchboard"


def identity(pid):
    fields = Path(f"/proc/{pid}/stat").read_text().rsplit(")", 1)[1].split()
    return int(fields[19])


def wait(check):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        try:
            value = check()
            if value:
                return value
        except (OSError, ValueError, KeyError):
            pass
        time.sleep(.01)
    raise AssertionError("Waybar publication timed out")


with tempfile.TemporaryDirectory(prefix="switchboard-waybar-") as tmp:
    run = Path(tmp, "run")
    run.mkdir()
    env = dict(os.environ, SWITCHBOARD_RUNTIME_DIR=str(run), SWITCHBOARD_STATE_DIR=tmp + "/state", XDG_CONFIG_HOME=tmp + "/config", SWITCHBOARD_WAYBAR_NO_LAUNCH="1")
    subprocess.run([str(BIN), "display", "mode", "circles"], env=env, check=True, stdout=subprocess.DEVNULL)
    owner = subprocess.Popen(["sleep", "60"])
    publisher = None
    boot = Path("/proc/sys/kernel/random/boot_id").read_text().strip().replace("-", "")
    view = {"v": 1, "publisher_pid": owner.pid, "publisher_started": identity(owner.pid), "publisher_boot": boot,
        "targets": [{"pid": 42, "starttime": 100, "boot": boot, "title": "task <&>", "project": "switchboard", "agent": "claude", "status": 1, "focused": True, "tty": 1, "observed_at": int(time.time() * 1000)}]}

    def publish(value):
        path = run / "live.next"
        path.write_text(json.dumps(value))
        path.replace(run / "live.json")

    def frame():
        return json.loads((run / "display.json").read_text())

    try:
        publish(view)
        publisher = subprocess.Popen([str(BIN), "waybar", "serve"], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        wait(lambda: frame()["connected"] and frame()["sessions"])
        assert frame()["sessions"][0]["classes"] == ["working", "focused"]
        assert "&lt;&amp;&gt;" in (run / "waybar-circles.ini").read_text()
        before = time.monotonic()
        view["targets"][0]["status"] = 3
        publish(view)
        wait(lambda: frame()["sessions"][0]["status"] == "permission")
        assert time.monotonic() - before < 1
        subprocess.run([str(BIN), "display", "mode", "toggle"], env=env, check=True, stdout=subprocess.DEVNULL)
        wait(lambda: frame()["mode"] == "chips")
        slot = json.loads(subprocess.check_output([str(BIN), "waybar", "slot", "0"], env=env))
        assert slot["selector"].startswith("boot:")
        duplicate = subprocess.run([str(BIN), "waybar", "serve"], env=env, capture_output=True, timeout=5)
        assert duplicate.returncode != 0 and b"already running" in duplicate.stderr
        owner.terminate()
        owner.wait(timeout=5)
        wait(lambda: not frame()["connected"])
        assert frame()["sessions"] == []
        assert json.loads((run / "slot-0.json").read_text())["text"] == ""
        owner = subprocess.Popen(["sleep", "60"])
        view.update(publisher_pid=owner.pid, publisher_started=identity(owner.pid))
        publish(view)
        wait(lambda: frame()["connected"] and frame()["sessions"])
        print("PASS: native frame, slots, rename wakeups, mode switch, stable selectors, single publisher, daemon death/recovery")
    finally:
        owner.terminate()
        owner.wait(timeout=5)
        if publisher and publisher.poll() is None:
            publisher.send_signal(signal.SIGTERM)
            try:
                publisher.wait(timeout=5)
            except subprocess.TimeoutExpired:
                print("publisher PID", publisher.pid)
                print(Path(f"/proc/{publisher.pid}/wchan").read_text())
                print("\n".join(line for line in Path(f"/proc/{publisher.pid}/status").read_text().splitlines() if line.startswith(("State:", "Sig", "Threads:"))))
                for thread in Path(f"/proc/{publisher.pid}/task").iterdir():
                    print(thread.name, (thread / "wchan").read_text())
                publisher.kill()
                publisher.wait(timeout=5)
                print(publisher.stderr.read().decode())
                raise
        if publisher and publisher.returncode:
            print(publisher.stderr.read().decode())
