import ctypes
from datetime import datetime, timezone, timedelta
import gzip
import http.client
import json
import os
from pathlib import Path
import pty
import signal
import socket
import subprocess
import sys
import tempfile
import time


ROOT = Path(__file__).resolve().parent.parent
DAEMON = ROOT / "target/debug/switchboard"
HOOK = ROOT / "target/debug/switchboard-hook"


def wait_for(check):
    end = time.monotonic() + 10
    while time.monotonic() < end:
        result = check()
        if result:
            return result
        time.sleep(0.025)
    raise AssertionError("timed out")


with tempfile.TemporaryDirectory(prefix="switchboard-smoke-") as tmp:
    with socket.socket() as port_probe:
        port_probe.bind(("127.0.0.1", 0))
        port = port_probe.getsockname()[1]
    env = dict(os.environ, SWITCHBOARD_RUNTIME_DIR=tmp + "/run", SWITCHBOARD_STATE_DIR=tmp + "/state", SWITCHBOARD_LISTEN=f"127.0.0.1:{port}", SWITCHBOARD_CLAUDE_PROJECTS=tmp + "/projects")
    session = "12345678-1234-1234-1234-123456789abc"
    encoded = "".join(c if c.isascii() and c.isalnum() else "-" for c in str(ROOT))
    project = Path(tmp, "projects", encoded)
    artifacts = project / session / "subagents"
    artifacts.mkdir(parents=True)
    timestamp = datetime.now(timezone.utc) - timedelta(seconds=1)
    usage = {"timestamp": timestamp.isoformat(), "message": {"id": "message", "model": "test", "usage": {"input_tokens": 10, "output_tokens": 2}, "stop_reason": "end_turn"}}
    (project / f"{session}.jsonl").write_text(json.dumps(usage) + "\n")
    (artifacts / "agent-child.meta.json").write_text('{"agentType":"Explore"}')
    prompt = {"type": "user", "timestamp": (timestamp - timedelta(seconds=1)).isoformat(), "message": {"role": "user", "content": "explore"}}
    reply = dict(usage, type="assistant")
    (artifacts / "agent-child.jsonl").write_text(json.dumps(prompt) + "\n" + json.dumps(reply) + "\n")
    processes = []
    child, fd = pty.fork()
    if child == 0:
        if sys.platform != "linux":
            # macOS has no comm override and its Python launcher drops argv[0];
            # bash keeps argv[0] as "claude", which discovery matches.
            script = 'while read -r line; do printf \'{"session_id":"%s","tool_name":"AskUserQuestion","tool_use_id":"call"}\' "$SMOKE_SESSION" | "$SMOKE_HOOK" claude "$line" || exit 1; done'
            os.execve("/bin/bash", ["claude", "-c", script], dict(env, SMOKE_SESSION=session, SMOKE_HOOK=str(HOOK)))
        ctypes.CDLL(None).prctl(15, b"claude", 0, 0, 0)
        while True:
            line = sys.stdin.readline()
            if not line:
                os._exit(0)
            subprocess.run([str(HOOK), "claude", line.strip()], input=json.dumps({
                "session_id": session,
                "tool_name": "AskUserQuestion", "tool_use_id": "call",
            }).encode(), env=env, check=True)
    try:
        daemon = subprocess.Popen([str(DAEMON)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        processes.append(daemon)
        feed = Path(tmp + "/run/live.json")

        row_pid = child

        def row():
            try:
                return next((t for t in json.loads(feed.read_text())["targets"] if t["pid"] == row_pid), None)
            except (OSError, ValueError):
                return None

        wait_for(row)
        duplicate = subprocess.run([str(DAEMON)], env=env, capture_output=True, timeout=5)
        assert duplicate.returncode != 0 and b"already running" in duplicate.stderr
        other_env = dict(env, SWITCHBOARD_RUNTIME_DIR=tmp + "/other-run")
        duplicate_state = subprocess.run([str(DAEMON)], env=other_env, capture_output=True, timeout=5)
        assert duplicate_state.returncode != 0 and b"is locked" in duplicate_state.stderr
        assert row()["status"] == 0
        for event, status in [("SessionStart", 0), ("RunStart", 1), ("PreToolUse", 3), ("PostToolUse", 1), ("RunEnd", 2)]:
            os.write(fd, (event + "\n").encode())
            wait_for(lambda: row() and row()["status"] == status and row()["session"] is not None)
        response = subprocess.check_output([str(DAEMON), "list"], env=env)
        assert any(t["pid"] == row_pid for t in json.loads(response)["targets"])
        bar = json.loads(subprocess.check_output([str(DAEMON), "bar"], env=env))
        assert "agents" in bar["text"]
        path = "/api/timeline?day=" + time.strftime("%Y-%m-%d")

        # Usage is read from SQLite, which the history thread writes about a second behind.
        def timeline_with_usage():
            conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            conn.request("GET", path, headers={"Accept-Encoding": "gzip"})
            response = conn.getresponse()
            assert response.status == 200
            etag = response.getheader("ETag")
            timeline = json.loads(gzip.decompress(response.read()))
            conn.close()
            return (etag, timeline) if timeline["totals"]["tok_in"] == 20 else None

        etag, timeline = wait_for(timeline_with_usage)
        assert any(t["pid"] == child for t in timeline["lanes"])
        assert any(t["children"] for t in timeline["lanes"] if t["pid"] == child)
        assert timeline["totals"]["cost_usd"] is None
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        conn.request("GET", path, headers={"If-None-Match": etag})
        response = conn.getresponse()
        assert response.status == 304
        response.read()
        conn.close()
        daemon.send_signal(signal.SIGINT)
        daemon.wait(timeout=10)
        assert daemon.returncode == 0
        daemon = subprocess.Popen([str(DAEMON)], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        processes.append(daemon)
        wait_for(lambda: subprocess.run([str(DAEMON), "list"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0)
        wait_for(lambda: row() and row()["status"] == 2)
        os.kill(child, signal.SIGTERM)
        # macOS holds an exiting pty process until the master drains or closes.
        os.close(fd)
        fd = None
        os.waitpid(child, 0)
        child = None
        wait_for(lambda: row() is None)
        print("PASS: discovery, hooks, attention, children, usage, client, feed, HTTP, gzip, ETag, replay, death")
    except Exception:
        print("daemon return codes:", [p.poll() for p in processes], file=sys.stderr)
        if feed.exists():
            print("feed:", feed.read_text(), file=sys.stderr)
        for proc in processes:
            if proc.poll() is not None:
                print(proc.stderr.read().decode(), file=sys.stderr)
        raise
    finally:
        if child is not None:
            os.kill(child, signal.SIGTERM)
            if fd is not None:
                os.close(fd)
                fd = None
            os.waitpid(child, 0)
        if fd is not None:
            os.close(fd)
        for proc in processes:
            if proc.poll() is None:
                proc.send_signal(signal.SIGINT)
                proc.wait(timeout=10)
