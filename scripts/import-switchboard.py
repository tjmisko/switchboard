#!/usr/bin/env python3
import argparse
import hashlib
import json
import math
import re
import sqlite3
import sys
from collections import defaultdict
from datetime import datetime, timedelta, timezone
from pathlib import Path
from zoneinfo import ZoneInfo

SENTINEL_BOOT = b"the Go version\x00\x00"
ZONE_NAME = "America/Los_Angeles"
DEFAULT_SOURCE = "~/.local/state/switchboard/history"
TOKEN_FIELDS = ("tok_in", "tok_out", "tok_cache_read", "tok_cache_create")
STATES = {"working": 1, "idle": 2, "permission": 3, "delegating": 4}
STATUS_NAMES = {1: "working", 2: "idle", 3: "attention", 4: "delegating"}
EPOCH = datetime(1970, 1, 1, tzinfo=timezone.utc)
TS_PATTERN = re.compile(
    r"^(\d{4})-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)(?:\.(\d+))?(Z|[+-]\d\d:\d\d)$"
)

SCHEMA = """
CREATE TABLE IF NOT EXISTS children (
    session TEXT NOT NULL,
    id TEXT NOT NULL,
    label TEXT NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    suspect INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (session, id)
);
CREATE INDEX IF NOT EXISTS children_start ON children (start);
CREATE INDEX IF NOT EXISTS children_end ON children (end);
CREATE TABLE IF NOT EXISTS tz_changes (
    at INTEGER NOT NULL,
    offset_seconds INTEGER NOT NULL,
    name TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS usage (
    session TEXT NOT NULL,
    message TEXT NOT NULL,
    event_at INTEGER NOT NULL,
    at INTEGER NOT NULL,
    pid INTEGER NOT NULL,
    starttime INTEGER NOT NULL,
    boot BLOB NOT NULL,
    model TEXT NOT NULL,
    input INTEGER NOT NULL,
    output INTEGER NOT NULL,
    cache_read INTEGER NOT NULL,
    cache_create INTEGER NOT NULL,
    cost_micros INTEGER,
    PRIMARY KEY (session, message)
);
CREATE INDEX IF NOT EXISTS usage_at ON usage (at);
CREATE TABLE IF NOT EXISTS agents (
    pid INTEGER NOT NULL,
    starttime INTEGER NOT NULL,
    boot BLOB NOT NULL,
    harness TEXT NOT NULL,
    project TEXT NOT NULL,
    title TEXT NOT NULL,
    session TEXT,
    observed_at INTEGER NOT NULL,
    ended_at INTEGER,
    PRIMARY KEY (pid, starttime, boot)
);
CREATE TABLE IF NOT EXISTS runs (
    pid INTEGER NOT NULL,
    starttime INTEGER NOT NULL,
    boot BLOB NOT NULL,
    session TEXT NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    status INTEGER NOT NULL,
    PRIMARY KEY (pid, starttime, boot, session, start)
);
CREATE INDEX IF NOT EXISTS runs_start ON runs (start);
CREATE INDEX IF NOT EXISTS runs_end ON runs (end);
CREATE TABLE IF NOT EXISTS child_attention (
    session TEXT NOT NULL,
    id TEXT NOT NULL,
    start INTEGER NOT NULL,
    end INTEGER NOT NULL,
    user_input INTEGER NOT NULL,
    placeholder INTEGER NOT NULL,
    PRIMARY KEY (session, id, start)
);
CREATE INDEX IF NOT EXISTS child_attention_start ON child_attention (start);
CREATE INDEX IF NOT EXISTS child_attention_end ON child_attention (end);
CREATE TABLE IF NOT EXISTS activity_edges (
    at INTEGER NOT NULL,
    active INTEGER NOT NULL,
    UNIQUE (at, active)
);
CREATE TABLE IF NOT EXISTS events (
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    at INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    key BLOB,
    bytes BLOB NOT NULL
);
CREATE INDEX IF NOT EXISTS events_key ON events (key, seq);
CREATE INDEX IF NOT EXISTS events_at ON events (at);
CREATE TABLE IF NOT EXISTS live (
    key BLOB PRIMARY KEY,
    since INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS go_import_children (
    session TEXT NOT NULL,
    id TEXT NOT NULL,
    PRIMARY KEY (session, id)
);
CREATE TABLE IF NOT EXISTS takeovers (
    victim BLOB NOT NULL,
    taker BLOB NOT NULL,
    since INTEGER NOT NULL,
    PRIMARY KEY (victim, taker)
);
"""

SCHEMA_VERSION = 6

CHILD_INSERT = """
INSERT OR IGNORE INTO children (session, id, label, start, end, suspect)
VALUES (:session, :id, :label, :start, :end, :suspect)
"""

TERMINAL_LIFECYCLES = ("completed", "interrupted", "not_found")
CHILD_CAP_MS = 3 * 3600 * 1000
CHILD_CAPPED_LENGTH_MS = 30 * 60 * 1000
CHILD_GUESSED_SUSPECT_MS = 30 * 60 * 1000


def parse_ts(text):
    match = TS_PATTERN.match(text) if isinstance(text, str) else None
    if match is None:
        return None
    year, month, day, hour, minute, second, fraction, _ = match.groups()
    offset_seconds = parse_offset(text)
    if offset_seconds is None:
        return None
    try:
        moment = datetime(
            int(year), int(month), int(day), int(hour), int(minute), int(second),
            tzinfo=timezone(timedelta(seconds=offset_seconds)),
        )
    except ValueError:
        return None
    millis = int(((fraction or "")[:3]).ljust(3, "0"))
    return (moment - EPOCH) // timedelta(seconds=1) * 1000 + millis


def parse_offset(text):
    match = TS_PATTERN.match(text) if isinstance(text, str) else None
    if match is None:
        return None
    zone = match.group(8)
    if zone == "Z":
        return 0
    sign = -1 if zone[0] == "-" else 1
    return sign * (int(zone[1:3]) * 3600 + int(zone[4:6]) * 60)


def parse_line(line):
    try:
        record = json.loads(line)
    except ValueError:
        return None
    if not isinstance(record, dict) or not isinstance(record.get("type"), str):
        return None
    ts_ms = parse_ts(record.get("ts"))
    if ts_ms is None:
        return None
    record["_ms"] = ts_ms
    record["_offset"] = None if record["ts"].endswith("Z") else parse_offset(record["ts"])
    return record


def read_records(source):
    records = []
    stats = {"lines": 0, "blank": 0, "malformed": 0, "files": 0}
    for path in sorted(Path(source).expanduser().glob("*.jsonl")):
        if path.name.startswith(".") or not path.is_file():
            continue
        stats["files"] += 1
        with open(path, encoding="utf-8", errors="replace") as handle:
            for line in handle:
                if not line.strip():
                    stats["blank"] += 1
                    continue
                stats["lines"] += 1
                record = parse_line(line)
                if record is None:
                    stats["malformed"] += 1
                    continue
                records.append(record)
    return records, stats


def lane_key(record):
    pid = record.get("pid")
    if not isinstance(pid, int) or isinstance(pid, bool):
        pid = 0
    return pid, record["session_id"]


def has_session(record):
    session = record.get("session_id")
    return isinstance(session, str) and session != ""


def as_count(value):
    if isinstance(value, bool) or not isinstance(value, int):
        return 0
    return value


def collect_lanes(records):
    lanes = {}
    for record in records:
        if not has_session(record):
            continue
        key = lane_key(record)
        lane = lanes.get(key)
        if lane is None:
            lane = {
                "first": record["_ms"], "last": record["_ms"], "harness": "",
                "cwd": "", "project": "", "label": "", "end": None,
            }
            lanes[key] = lane
        lane["last"] = max(lane["last"], record["_ms"])
        if record.get("agent") and not lane["harness"]:
            lane["harness"] = record["agent"]
        if record.get("cwd"):
            lane["cwd"] = record["cwd"]
        if record.get("project"):
            lane["project"] = record["project"]
        if record["type"] == "session_label" and record.get("label"):
            lane["label"] = record["label"]
        if record["type"] == "session_end":
            lane["end"] = max(lane["end"] or 0, record["_ms"])
    return lanes


def assign_starttimes(lanes):
    taken = set()
    starttimes = {}
    for key in sorted(lanes, key=lambda k: (lanes[k]["first"], k)):
        pid = key[0]
        starttime = lanes[key]["first"]
        while (pid, starttime) in taken:
            starttime += 1
        taken.add((pid, starttime))
        starttimes[key] = starttime
    return starttimes


def project_name(lane):
    if lane["cwd"]:
        return Path(lane["cwd"].rstrip("/")).name
    return lane["project"]


def build_agents(lanes, starttimes, cutoff):
    agents = []
    for key, lane in lanes.items():
        observed_at = starttimes[key]
        if cutoff is not None and observed_at >= cutoff:
            continue
        ended_at = lane["end"] if lane["end"] is not None else lane["last"]
        ended_at = max(ended_at, observed_at)
        if cutoff is not None:
            ended_at = min(ended_at, cutoff)
        agents.append({
            "pid": key[0], "starttime": starttimes[key], "harness": lane["harness"],
            "project": project_name(lane), "title": lane["label"] or lane["harness"],
            "session": key[1], "observed_at": observed_at, "ended_at": ended_at,
        })
    return agents


def lane_runs(transitions, observed_at, ended_at):
    valid = [t for t in transitions if t["to"] in STATES]
    if not valid:
        return []
    segments = []
    first = valid[0]
    if first["from"] in STATES:
        dur = first["dur"]
        start = max(observed_at, first["ms"] - dur) if dur is not None else observed_at
        segments.append([min(start, first["ms"]), first["ms"], STATES[first["from"]]])
    for index, transition in enumerate(valid):
        end = valid[index + 1]["ms"] if index + 1 < len(valid) else ended_at
        segments.append([transition["ms"], end, STATES[transition["to"]]])
    runs = []
    for start, end, status in segments:
        end = min(end, ended_at)
        if end <= start:
            continue
        if runs and runs[-1][2] == status and runs[-1][1] == start:
            runs[-1][1] = end
            continue
        runs.append([start, end, status])
    return runs


def build_runs(records, starttimes, agents):
    by_lane = defaultdict(list)
    for record in records:
        if record["type"] != "transition" or not has_session(record):
            continue
        dur = record.get("dur_prev_ms")
        by_lane[lane_key(record)].append({
            "ms": record["_ms"], "from": record.get("from"), "to": record.get("to"),
            "dur": dur if isinstance(dur, int) and not isinstance(dur, bool) else None,
        })
    kept = {(a["pid"], a["session"]): a for a in agents}
    runs = []
    for key, transitions in by_lane.items():
        agent = kept.get(key)
        if agent is None:
            continue
        for start, end, status in lane_runs(transitions, agent["observed_at"], agent["ended_at"]):
            runs.append({
                "pid": key[0], "starttime": starttimes[key], "session": key[1],
                "start": start, "end": end, "status": status,
            })
    return runs


def child_end(start, states, stops, parent_last):
    terminal = [ms for ms, lifecycle, has_parent in states
                if ms >= start and has_parent and lifecycle in TERMINAL_LIFECYCLES]
    if terminal:
        return min(terminal), "a"
    later = [ms for ms, _, _ in states if ms >= start]
    if later:
        return max(later), "b"
    if stops:
        return max(stops), "c"
    return parent_last, "d"


def build_children(records, lanes, native_sessions=()):
    session_last = defaultdict(int)
    for (_, session), lane in lanes.items():
        session_last[session] = max(session_last[session], lane["last"])
    spawns = defaultdict(list)
    stops = defaultdict(list)
    states = defaultdict(list)
    labels = {}
    for record in records:
        if not has_session(record):
            continue
        if record["type"] == "agent_state":
            thread = record.get("thread_id")
            if isinstance(thread, str) and thread != "":
                states[(record["session_id"], thread)].append(
                    (record["_ms"], record.get("to_lifecycle"), bool(record.get("parent_thread_id")))
                )
            continue
        if record["type"] not in ("subagent_spawn", "subagent_stop"):
            continue
        agent_id = record.get("agent_id")
        if not isinstance(agent_id, str) or agent_id == "":
            continue
        key = (record["session_id"], agent_id)
        if record["type"] == "subagent_spawn":
            spawns[key].append(record["_ms"])
        else:
            stops[key].append(record["_ms"])
        if record.get("agent_type"):
            labels[key] = record["agent_type"]
    children = []
    skipped = 0
    capped = 0
    for key in sorted(set(spawns) | set(stops)):
        if key[0] in native_sessions:
            skipped += 1
            continue
        start = min(spawns[key] or stops[key])
        end, source = child_end(start, states[key], stops[key], session_last[key[0]])
        end = max(end, start)
        was_capped = end - start > CHILD_CAP_MS
        if was_capped:
            end = start + CHILD_CAPPED_LENGTH_MS
            capped += 1
        guessed_long = source != "a" and end - start > CHILD_GUESSED_SUSPECT_MS
        children.append({
            "session": key[0], "id": key[1], "label": labels.get(key, ""),
            "start": start, "end": end, "end_source": source,
            "suspect": int(was_capped or guessed_long),
        })
    return children, skipped, capped


def usage_message(record):
    if record.get("agent") == "claude" and record.get("provider_message_id"):
        return record["provider_message_id"]
    if record.get("usage_event_id"):
        return record["usage_event_id"]
    if record.get("provider_message_id"):
        return None
    fields = [record["ts"], record.get("model") or ""]
    fields += [str(as_count(record.get(name))) for name in TOKEN_FIELDS]
    return "go:" + hashlib.sha256("\0".join(fields).encode()).hexdigest()[:24]


def cost_micros(record):
    cost = record.get("cost")
    value = cost.get("api_equivalent_usd") if isinstance(cost, dict) else None
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    if not math.isfinite(value) or value < 0:
        return None
    return round(value * 1e6)


def build_usage(records, starttimes, owned_sessions):
    best = {}
    for record in records:
        if record["type"] != "usage_sample" or not has_session(record):
            continue
        message = usage_message(record)
        if message is None:
            continue
        revision = as_count(record.get("usage_revision"))
        key = (record["session_id"], message)
        if key in best and best[key][0] > revision:
            continue
        best[key] = (revision, record)
    rows = []
    skipped = set()
    for (session, message), (_, record) in sorted(best.items()):
        if session in owned_sessions:
            skipped.add(session)
            continue
        lane = lane_key(record)
        input_tokens = as_count(record.get("tok_in"))
        if record.get("agent") == "codex":
            cached = as_count(record.get("tok_cache_read")) + as_count(record.get("tok_cache_create"))
            input_tokens = max(0, input_tokens - cached)
        rows.append({
            "session": session, "message": message, "event_at": record["_ms"],
            "at": record["_ms"], "pid": lane[0], "starttime": starttimes[lane],
            "model": record.get("model") or "",
            "input": input_tokens,
            "output": as_count(record.get("tok_out")),
            "cache_read": as_count(record.get("tok_cache_read")),
            "cache_create": as_count(record.get("tok_cache_create")),
            "cost_micros": cost_micros(record),
        })
    return rows, len(skipped)


def build_edges(records, cutoff):
    edges = set()
    for record in records:
        if record["type"] != "activity" or record.get("to") not in ("active", "idle"):
            continue
        if cutoff is not None and record["_ms"] >= cutoff:
            continue
        edges.add((record["_ms"], 1 if record["to"] == "active" else 0))
    return sorted(edges)


def build_tz_changes(records, cutoff):
    changes = []
    previous = None
    for record in records:
        offset = record["_offset"]
        if offset is None or offset == previous:
            continue
        previous = offset
        if cutoff is not None and record["_ms"] >= cutoff:
            continue
        changes.append({"at": record["_ms"], "offset_seconds": offset, "name": ZONE_NAME})
    return changes


def build_import(records, cutoff, owned_sessions, native_child_sessions=()):
    ordered = sorted(records, key=lambda r: r["_ms"])
    lanes = collect_lanes(ordered)
    starttimes = assign_starttimes(lanes)
    agents = build_agents(lanes, starttimes, cutoff)
    usage, skipped = build_usage(ordered, starttimes, owned_sessions)
    children, children_skipped, children_capped = build_children(
        ordered, lanes, set(native_child_sessions)
    )
    return {
        "cutoff": cutoff,
        "agents": agents,
        "runs": build_runs(ordered, starttimes, agents),
        "children": children,
        "children_skipped": children_skipped,
        "children_capped": children_capped,
        "usage": usage,
        "usage_sessions_skipped": skipped,
        "edges": build_edges(ordered, cutoff),
        "tz_changes": build_tz_changes(ordered, cutoff),
    }


def create_schema(conn):
    conn.executescript(SCHEMA)
    columns = [row[1] for row in conn.execute("PRAGMA table_info(children)")]
    if "suspect" not in columns:
        conn.execute("ALTER TABLE children ADD COLUMN suspect INTEGER NOT NULL DEFAULT 0")
    if conn.execute("PRAGMA user_version").fetchone()[0] < SCHEMA_VERSION:
        conn.execute(f"PRAGMA user_version = {SCHEMA_VERSION}")


def write_import(conn, data):
    create_schema(conn)
    with conn:
        conn.execute(
            "DELETE FROM children WHERE (session, id) IN (SELECT session, id FROM go_import_children)"
        )
        conn.execute("DELETE FROM go_import_children")
        for table in ("agents", "runs", "usage"):
            conn.execute(f"DELETE FROM {table} WHERE boot = ?", (SENTINEL_BOOT,))
        conn.executemany(
            "INSERT INTO agents VALUES (:pid, :starttime, :boot, :harness, :project, :title,"
            " :session, :observed_at, :ended_at)",
            [{**row, "boot": SENTINEL_BOOT} for row in data["agents"]],
        )
        conn.executemany(
            "INSERT INTO runs VALUES (:pid, :starttime, :boot, :session, :start, :end, :status)",
            [{**row, "boot": SENTINEL_BOOT} for row in data["runs"]],
        )
        conn.executemany(
            "INSERT INTO usage VALUES (:session, :message, :event_at, :at, :pid, :starttime,"
            " :boot, :model, :input, :output, :cache_read, :cache_create, :cost_micros)",
            [{**row, "boot": SENTINEL_BOOT} for row in data["usage"]],
        )
        for child in data["children"]:
            inserted = conn.execute(CHILD_INSERT, child)
            if inserted.rowcount == 1:
                conn.execute(
                    "INSERT INTO go_import_children VALUES (?, ?)", (child["session"], child["id"])
                )
        conn.executemany("INSERT OR IGNORE INTO activity_edges VALUES (?, ?)", data["edges"])
        for change in data["tz_changes"]:
            exists = conn.execute(
                "SELECT 1 FROM tz_changes WHERE at = ? AND offset_seconds = ?",
                (change["at"], change["offset_seconds"]),
            ).fetchone()
            if exists:
                continue
            conn.execute(
                "INSERT INTO tz_changes VALUES (:at, :offset_seconds, :name)", change
            )


def month_of(millis):
    moment = datetime.fromtimestamp(millis / 1000, ZoneInfo(ZONE_NAME))
    return moment.strftime("%Y-%m")


def report(data):
    months = defaultdict(lambda: defaultdict(float))
    for agent in data["agents"]:
        months[month_of(agent["observed_at"])]["agents"] += 1
    for run in data["runs"]:
        month = months[month_of(run["start"])]
        month["runs"] += 1
        month[f"hours_{run['status']}"] += (run["end"] - run["start"]) / 3_600_000
    for child in data["children"]:
        months[month_of(child["start"])]["children"] += 1
    for row in data["usage"]:
        month = months[month_of(row["at"])]
        month["usage"] += 1
        for field in ("input", "output", "cache_read", "cache_create"):
            month[field] += row[field]
    lines = []
    for name in sorted(months):
        month = months[name]
        hours = " ".join(
            f"{STATUS_NAMES[s]}={month[f'hours_{s}']:.1f}h" for s in sorted(STATUS_NAMES)
        )
        lines.append(
            f"{name} agents={int(month['agents'])} runs={int(month['runs'])} {hours}"
            f" children={int(month['children'])} usage={int(month['usage'])}"
            f" in={int(month['input'])} out={int(month['output'])}"
            f" cache_read={int(month['cache_read'])} cache_create={int(month['cache_create'])}"
        )
    sources = defaultdict(int)
    for child in data["children"]:
        sources[child["end_source"]] += 1
    suspect = sum(child["suspect"] for child in data["children"])
    lines.append(
        "children end sources " + " ".join(f"{name}={sources[name]}" for name in "abcd")
        + f" capped={data['children_capped']} suspect={suspect}"
        + f" skipped_switchboard_owned={data['children_skipped']}"
    )
    lines.append(
        f"totals agents={len(data['agents'])} runs={len(data['runs'])}"
        f" children={len(data['children'])} usage={len(data['usage'])}"
        f" edges={len(data['edges'])} tz_changes={len(data['tz_changes'])}"
    )
    return lines


def native_child_sessions(conn):
    try:
        rows = conn.execute(
            "SELECT DISTINCT session FROM children"
            " WHERE (session, id) NOT IN (SELECT session, id FROM go_import_children)"
        ).fetchall()
    except sqlite3.OperationalError:
        try:
            rows = conn.execute("SELECT DISTINCT session FROM children").fetchall()
        except sqlite3.OperationalError:
            return set()
    return {row[0] for row in rows}


def existing_cutoff(conn):
    try:
        row = conn.execute(
            "SELECT min(start) FROM runs WHERE boot != ?", (SENTINEL_BOOT,)
        ).fetchone()
    except sqlite3.OperationalError:
        return None
    return row[0]


def owned_usage_sessions(conn):
    try:
        rows = conn.execute(
            "SELECT DISTINCT session FROM usage WHERE boot != ?", (SENTINEL_BOOT,)
        ).fetchall()
    except sqlite3.OperationalError:
        return set()
    return {row[0] for row in rows}


def open_database(path, dry_run):
    path = Path(path).expanduser()
    if not dry_run:
        conn = sqlite3.connect(path)
        conn.execute("PRAGMA busy_timeout = 5000")
        create_schema(conn)
        return conn
    if not path.exists():
        return None
    conn = sqlite3.connect(f"file:{path}?mode=ro", uri=True)
    conn.execute("PRAGMA busy_timeout = 5000")
    return conn


def format_ms(millis):
    if millis is None:
        return "none"
    return f"{millis} ({datetime.fromtimestamp(millis / 1000, timezone.utc).isoformat()})"


def main(argv=None):
    parser = argparse.ArgumentParser()
    parser.add_argument("--db", required=True)
    parser.add_argument("--source", default=DEFAULT_SOURCE)
    parser.add_argument("--cutoff-ms", type=int)
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args(argv)

    records, stats = read_records(args.source)
    conn = open_database(args.db, args.dry_run)
    cutoff = args.cutoff_ms
    owned = set()
    native_children = set()
    if conn is not None:
        if cutoff is None:
            cutoff = existing_cutoff(conn)
        owned = owned_usage_sessions(conn)
        native_children = native_child_sessions(conn)
    data = build_import(records, cutoff, owned, native_children)
    if not args.dry_run:
        write_import(conn, data)
    if conn is not None:
        conn.close()

    print(f"files read: {stats['files']}")
    print(f"lines read: {stats['lines']}")
    print(f"malformed skipped: {stats['malformed']}")
    print(f"blank skipped: {stats['blank']}")
    print(f"cutoff: {format_ms(cutoff)}")
    print(f"usage sessions skipped (owned by switchboard): {data['usage_sessions_skipped']}")
    print("dry run, nothing written" if args.dry_run else "written")
    for line in report(data):
        print(line)
    return 0


if __name__ == "__main__":
    sys.exit(main())
