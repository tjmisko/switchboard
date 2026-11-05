from datetime import datetime, timedelta
from pathlib import Path
import struct
import sys

state, day, live_pid = Path(sys.argv[1]), sys.argv[2], int(sys.argv[3])
boot = int(Path("/proc/sys/kernel/random/boot_id").read_text().strip().replace("-", ""), 16)
starttime = int(Path(f"/proc/{live_pid}/stat").read_text().rsplit(")", 1)[1].split()[19])
t0 = int(datetime.strptime(day, "%Y-%m-%d").astimezone().timestamp() * 1000)
records = []


def field(tag, text):
    value = text.encode()
    return struct.pack("<BH", tag, len(value)) + value


def key(pid, started):
    return struct.pack("<iQ", pid, started) + boot.to_bytes(16, "little")


def event(kind, at, body):
    record = struct.pack("<BBq", 1, kind, at) + body
    records.append(struct.pack("<I", len(record)) + record)


for index, (agent, project, label) in enumerate([(0, "switchboard", "port-dashboard"), (1, "Widgets", "runtime-review"), (2, "switchboard", "waybar-cutover")]):
    pid = live_pid if index == 0 else 2_000_000_000 + index
    started = starttime if index == 0 else 100 + index
    identity = key(pid, started)
    session = f"12345678-1234-1234-1234-{index:012d}"
    start = t0 + (9 + index) * 3_600_000
    event(0, start, identity + struct.pack("<iiBB", 1, 34816 + index, agent, ord("S")) + field(1, f"/tmp/{project}"))

    def hook(at, action, correlation=None):
        payload = b"\1" + identity + struct.pack("<BB", action, 0) + field(2, session) + field(3, "") + field(5, label)
        if correlation:
            payload += field(4, correlation)
        event(3, at, payload)

    hook(start + 60_000, 2)
    hook(start + 30 * 60_000, 5, "call")
    hook(start + 35 * 60_000, 6, "call")
    hook(start + 90 * 60_000, 3)
    hook(start + 120 * 60_000, 2)
    if index == 0:
        a, b = start + 15 * 60_000, start + 70 * 60_000
        event(5, b, identity + struct.pack("<qqBq", a, b, 1, b) + field(2, session) + field(3, "child") + field(5, "Explore"))
    else:
        event(1, start + 180 * 60_000, identity)
    event(6, start + 130 * 60_000, identity + struct.pack("<qQQQQB", start + 130 * 60_000, 10000, 2000, 30000, 4000, 0) + field(2, session) + field(6, ["claude-test", "codex-test", "pi-test"][index]) + field(7, "message"))

log = state / "log"
log.mkdir(parents=True, exist_ok=True)
(log / f"{day}.sblog").write_bytes(b"".join(records))
