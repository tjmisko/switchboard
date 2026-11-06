import contextlib
import importlib.util
import io
import json
import shutil
import sqlite3
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "import-switchboard.py"
spec = importlib.util.spec_from_file_location("import_switchboard", SCRIPT)
assert spec is not None and spec.loader is not None
imp = importlib.util.module_from_spec(spec)
spec.loader.exec_module(imp)

TEST_ROOT = Path("~/.cache/switchboard-import/test-tmp").expanduser()
BASE = datetime(2026, 10, 20, tzinfo=timezone.utc)
BASE_MS = imp.parse_ts("2026-10-20T00:00:00Z")
OTHER_BOOT = b"\x01" * 16


def quiet_main(argv):
    with contextlib.redirect_stdout(io.StringIO()):
        return imp.main(argv)


def iso(seconds):
    return (BASE + timedelta(seconds=seconds)).strftime("%Y-%m-%dT%H:%M:%SZ")


def ms(seconds):
    return BASE_MS + seconds * 1000


def rec(seconds, type, **fields):
    line = json.dumps({"ts": iso(seconds), "type": type, **fields})
    return imp.parse_line(line)


def transition(seconds, old, new, session="s1", pid=10, dur=None, **extra):
    fields = {"session_id": session, "pid": pid, "agent": "claude", "from": old, "to": new}
    if dur is not None:
        fields["dur_prev_ms"] = dur
    return rec(seconds, "transition", **fields, **extra)


def build(records, cutoff=None, owned=(), native_child_sessions=()):
    return imp.build_import(records, cutoff, set(owned), set(native_child_sessions))


def run_spans(data):
    return [(r["start"], r["end"], r["status"]) for r in data["runs"]]


class TempDirCase(unittest.TestCase):
    def setUp(self):
        TEST_ROOT.mkdir(parents=True, exist_ok=True)
        self.dir = Path(tempfile.mkdtemp(dir=TEST_ROOT))
        self.addCleanup(shutil.rmtree, self.dir, True)

    def new_conn(self, name="h.sqlite"):
        conn = sqlite3.connect(self.dir / name)
        self.addCleanup(conn.close)
        imp.create_schema(conn)
        return conn


def dump(conn):
    tables = ("agents", "runs", "usage", "children", "activity_edges", "tz_changes")
    return {t: sorted(conn.execute(f"SELECT * FROM {t}").fetchall(), key=repr) for t in tables}


class ParseTs(unittest.TestCase):
    def test_should_parse_epoch_ms_when_zulu(self):
        self.assertEqual(imp.parse_ts("2026-10-20T07:13:26.162Z"), BASE_MS + 7 * 3600000 + 13 * 60000 + 26162)

    def test_should_apply_offset_when_numeric_offset(self):
        self.assertEqual(imp.parse_ts("2026-10-19T17:00:00-07:00"), BASE_MS)
        self.assertEqual(imp.parse_offset("2026-10-19T17:00:00-07:00"), -25200)

    def test_should_truncate_fraction_when_nine_digits(self):
        self.assertEqual(imp.parse_ts("2026-10-20T00:12:15.922474341-07:00"), BASE_MS + 7 * 3600000 + 12 * 60000 + 15922)

    def test_should_parse_whole_seconds_when_no_fraction(self):
        self.assertEqual(imp.parse_ts("2026-10-20T00:00:01Z"), BASE_MS + 1000)

    def test_should_return_none_when_text_is_not_a_timestamp(self):
        self.assertIsNone(imp.parse_ts("yesterday"))
        self.assertIsNone(imp.parse_ts(None))


class Runs(unittest.TestCase):
    def test_should_start_leading_run_at_duration_when_within_observed(self):
        records = [rec(0, "usage_sample", session_id="s1", pid=10), transition(100, "idle", "working", dur=40000),
                   rec(200, "session_end", session_id="s1", pid=10)]
        self.assertEqual(run_spans(build(records)), [(ms(60), ms(100), 2), (ms(100), ms(200), 1)])

    def test_should_clamp_leading_run_when_duration_precedes_observed(self):
        records = [rec(50, "session_label", session_id="s1", pid=10, label="x"),
                   transition(100, "idle", "working", dur=999000000),
                   rec(200, "session_end", session_id="s1", pid=10)]
        self.assertEqual(run_spans(build(records))[0], (ms(50), ms(100), 2))

    def test_should_produce_contiguous_runs_when_consecutive_transitions(self):
        records = [transition(10, "idle", "working", dur=0), transition(20, "working", "delegating"),
                   transition(30, "delegating", "permission"), rec(40, "session_end", session_id="s1", pid=10)]
        self.assertEqual(run_spans(build(records)), [(ms(10), ms(20), 1), (ms(20), ms(30), 4), (ms(30), ms(40), 3)])

    def test_should_end_last_run_at_session_end_when_present(self):
        records = [transition(10, "idle", "working", dur=0), rec(500, "session_end", session_id="s1", pid=10),
                   rec(900, "usage_sample", session_id="s1", pid=10)]
        data = build(records)
        self.assertEqual(run_spans(data)[-1][1], ms(500))
        self.assertEqual(data["agents"][0]["ended_at"], ms(500))

    def test_should_end_last_run_at_last_seen_when_no_session_end(self):
        records = [transition(10, "idle", "working", dur=0), rec(300, "usage_sample", session_id="s1", pid=10)]
        data = build(records)
        self.assertEqual(run_spans(data), [(ms(10), ms(300), 1)])
        self.assertEqual(data["agents"][0]["ended_at"], ms(300))

    def test_should_merge_runs_when_adjacent_status_matches(self):
        records = [transition(10, "idle", "working", dur=0), transition(20, "working", "working"),
                   transition(30, "working", "idle"), rec(40, "session_end", session_id="s1", pid=10)]
        self.assertEqual(run_spans(build(records)), [(ms(10), ms(30), 1), (ms(30), ms(40), 2)])

    def test_should_skip_record_when_state_unknown(self):
        records = [transition(10, "idle", "working", dur=0), transition(20, "working", "bogus"),
                   transition(30, "working", "idle"), rec(40, "session_end", session_id="s1", pid=10)]
        self.assertEqual(run_spans(build(records)), [(ms(10), ms(30), 1), (ms(30), ms(40), 2)])

    def test_should_drop_zero_length_runs_when_transitions_share_timestamp(self):
        records = [transition(10, "idle", "working", dur=0), transition(10, "working", "idle"),
                   rec(20, "session_end", session_id="s1", pid=10)]
        self.assertEqual(run_spans(build(records)), [(ms(10), ms(20), 2)])


class Lanes(unittest.TestCase):
    def test_should_split_lanes_when_one_pid_has_two_sessions(self):
        records = [rec(0, "session_label", session_id="a", pid=7, label="a"),
                   rec(0, "session_label", session_id="b", pid=7, label="b")]
        agents = build(records)["agents"]
        self.assertEqual(len(agents), 2)
        self.assertEqual(len({a["starttime"] for a in agents}), 2)

    def test_should_split_lanes_when_one_session_has_two_pids(self):
        records = [rec(0, "session_label", session_id="a", pid=7, label="a"),
                   rec(5, "session_label", session_id="a", pid=8, label="a")]
        agents = build(records)["agents"]
        self.assertEqual(sorted(a["pid"] for a in agents), [7, 8])

    def test_should_use_pid_zero_when_pid_missing(self):
        agents = build([rec(0, "session_end", session_id="a")])["agents"]
        self.assertEqual(agents[0]["pid"], 0)

    def test_should_use_latest_label_when_several_labels(self):
        records = [rec(0, "session_label", session_id="a", pid=7, agent="claude", label="old-1"),
                   rec(9, "session_label", session_id="a", pid=7, agent="claude", label="new-2")]
        self.assertEqual(build(records)["agents"][0]["title"], "new-2")

    def test_should_title_with_harness_when_no_label(self):
        records = [rec(0, "session_end", session_id="a", pid=7, agent="codex")]
        self.assertEqual(build(records)["agents"][0]["title"], "codex")

    def test_should_take_project_from_latest_cwd_basename_when_cwd_seen(self):
        records = [rec(0, "transition", session_id="a", pid=7, cwd="/h/Old", project="old"),
                   rec(5, "session_end", session_id="a", pid=7, cwd="/home/u/Projects/Widgets"),
                   rec(6, "usage_sample", session_id="a", pid=7, cwd="")]
        self.assertEqual(build(records)["agents"][0]["project"], "Widgets")

    def test_should_fall_back_to_go_project_when_cwd_never_seen(self):
        records = [rec(0, "session_end", session_id="a", pid=7, project="harbor")]
        self.assertEqual(build(records)["agents"][0]["project"], "harbor")


class Children(TempDirCase):
    def test_should_span_spawn_to_stop_when_both_present(self):
        records = [rec(10, "subagent_spawn", session_id="s", pid=1, agent_id="x", agent_type="explorer"),
                   rec(30, "subagent_stop", session_id="s", pid=1, agent_id="x", agent_type="explorer")]
        child = build(records)["children"][0]
        self.assertEqual((child["label"], child["start"], child["end"]), ("explorer", ms(10), ms(30)))

    def test_should_end_at_parent_last_seen_when_no_stop(self):
        records = [rec(10, "subagent_spawn", session_id="s", pid=1, agent_id="x", agent_type="t"),
                   rec(99, "usage_sample", session_id="s", pid=1)]
        self.assertEqual(build(records)["children"][0]["end"], ms(99))

    def test_should_keep_start_before_end_when_stop_file_sorts_first(self):
        (self.dir / "a.jsonl").write_text(
            json.dumps({"ts": iso(5), "type": "subagent_stop", "session_id": "s", "pid": 1, "agent_id": "x"}) + "\n")
        (self.dir / "b.jsonl").write_text(
            json.dumps({"ts": iso(20), "type": "subagent_spawn", "session_id": "s", "pid": 1, "agent_id": "x",
                        "agent_type": "t"}) + "\n")
        records, _ = imp.read_records(self.dir)
        child = build(records)["children"][0]
        self.assertLessEqual(child["start"], child["end"])
        self.assertEqual(child["start"], ms(20))

    def spawn(self, seconds, agent_id="x", session="s"):
        return rec(seconds, "subagent_spawn", session_id=session, pid=1, agent_id=agent_id, agent_type="t")

    def stop(self, seconds, agent_id="x", session="s"):
        return rec(seconds, "subagent_stop", session_id=session, pid=1, agent_id=agent_id)

    def state(self, seconds, lifecycle, agent_id="x", session="s", parent="s"):
        fields = {"session_id": session, "pid": 1, "thread_id": agent_id, "to_lifecycle": lifecycle}
        if parent:
            fields["parent_thread_id"] = parent
        return rec(seconds, "agent_state", **fields)

    def only_child(self, records, **kwargs):
        return build(records, **kwargs)["children"][0]

    def test_should_end_at_first_terminal_state_when_late_stop_present(self):
        records = [self.spawn(0), self.state(0, "running"), self.state(600, "completed"),
                   self.state(900, "completed"), self.stop(5000)]
        child = self.only_child(records)
        self.assertEqual((child["end"], child["end_source"]), (ms(600), "a"))

    def test_should_ignore_terminal_state_when_no_parent_thread(self):
        records = [self.spawn(0), self.state(0, "running"), self.state(600, "completed", parent=""), self.stop(900)]
        child = self.only_child(records)
        self.assertEqual((child["end"], child["end_source"]), (ms(600), "b"))

    def test_should_ignore_terminal_state_when_before_start(self):
        records = [self.state(5, "completed"), self.spawn(100), self.stop(900)]
        child = self.only_child(records)
        self.assertEqual((child["end"], child["end_source"]), (ms(900), "c"))

    def test_should_end_at_last_state_when_no_terminal_state(self):
        records = [self.spawn(0), self.state(10, "running"), self.state(300, "running"), self.stop(5000)]
        child = self.only_child(records)
        self.assertEqual((child["end"], child["end_source"]), (ms(300), "b"))

    def test_should_end_at_latest_stop_when_no_states(self):
        records = [self.spawn(0), self.stop(100), self.stop(200)]
        child = self.only_child(records)
        self.assertEqual((child["end"], child["end_source"]), (ms(200), "c"))

    def test_should_end_at_parent_last_seen_when_no_states_or_stop(self):
        records = [self.spawn(0), rec(400, "usage_sample", session_id="s", pid=1)]
        child = self.only_child(records)
        self.assertEqual((child["end"], child["end_source"]), (ms(400), "d"))

    def test_should_cap_to_thirty_minutes_when_evidence_beyond_three_hours(self):
        records = [self.spawn(0), self.state(3 * 3600 + 1, "completed")]
        data = build(records)
        self.assertEqual(data["children"][0]["end"], ms(1800))
        self.assertEqual(data["children_capped"], 1)

    def test_should_not_cap_when_evidence_exactly_three_hours(self):
        records = [self.spawn(0), self.state(3 * 3600, "completed")]
        data = build(records)
        self.assertEqual(data["children"][0]["end"], ms(3 * 3600))
        self.assertEqual(data["children_capped"], 0)

    def test_should_end_near_spawn_when_only_running_state_and_late_stop(self):
        records = [self.spawn(0), self.state(0, "running"), self.stop(6 * 86400)]
        child = self.only_child(records)
        self.assertEqual((child["start"], child["end"], child["end_source"]), (ms(0), ms(0), "b"))

    def test_should_skip_children_when_session_has_native_rows(self):
        conn = self.new_conn()
        conn.execute("INSERT INTO children (session, id, label, start, end) VALUES ('s', 'native', 'n', 1, 2)")
        conn.commit()
        before = conn.execute("SELECT * FROM children").fetchall()
        records = [self.spawn(0), self.stop(10), self.spawn(0, agent_id="y", session="free"),
                   self.stop(10, agent_id="y", session="free")]
        data = build(records, native_child_sessions=imp.native_child_sessions(conn))
        self.assertEqual(data["children_skipped"], 1)
        imp.write_import(conn, data)
        rows = conn.execute("SELECT * FROM children ORDER BY session").fetchall()
        self.assertEqual([r for r in rows if r[0] == "s"], before)
        self.assertEqual([r[0] for r in rows], ["free", "s"])

    def test_should_rewrite_only_imported_rows_when_rerun_after_native_added(self):
        conn = self.new_conn()
        records = [self.spawn(0), self.stop(10), self.spawn(0, agent_id="y", session="other"),
                   self.stop(10, agent_id="y", session="other")]
        imp.write_import(conn, build(records, native_child_sessions=imp.native_child_sessions(conn)))
        self.assertEqual(conn.execute("SELECT count(*) FROM children").fetchone()[0], 2)
        conn.execute("INSERT INTO children (session, id, label, start, end) VALUES ('s', 'late-native', 'n', 1, 2)")
        conn.commit()
        native = imp.native_child_sessions(conn)
        self.assertEqual(native, {"s"})
        imp.write_import(conn, build(records, native_child_sessions=native))
        rows = conn.execute("SELECT session, id FROM children ORDER BY session, id").fetchall()
        self.assertEqual(rows, [("other", "y"), ("s", "late-native")])
        self.assertEqual(conn.execute("SELECT session, id FROM go_import_children").fetchall(), [("other", "y")])


    def test_should_flag_suspect_when_the_end_was_capped(self):
        records = [self.spawn(0), self.state(3 * 3600 + 1, "completed")]
        self.assertEqual(self.only_child(records)["suspect"], 1)

    def test_should_not_flag_suspect_when_a_terminal_state_ends_a_long_child(self):
        records = [self.spawn(0), self.state(3 * 3600, "completed")]
        self.assertEqual(self.only_child(records)["suspect"], 0)

    def test_should_flag_suspect_when_a_guessed_end_is_over_thirty_minutes(self):
        for records in (
            [self.spawn(0), self.state(1801, "running")],
            [self.spawn(0), self.stop(1801)],
            [self.spawn(0), rec(1801, "usage_sample", session_id="s", pid=1)],
        ):
            self.assertEqual(self.only_child(records)["suspect"], 1)

    def test_should_not_flag_suspect_when_a_guessed_end_is_exactly_thirty_minutes(self):
        for records in (
            [self.spawn(0), self.state(1800, "running")],
            [self.spawn(0), self.stop(1800)],
            [self.spawn(0), rec(1800, "usage_sample", session_id="s", pid=1)],
        ):
            self.assertEqual(self.only_child(records)["suspect"], 0)

    def test_should_not_flag_suspect_when_a_terminal_state_ends_a_short_child(self):
        records = [self.spawn(0), self.state(60, "completed")]
        self.assertEqual(self.only_child(records)["suspect"], 0)

    def test_should_write_the_suspect_column_when_importing(self):
        conn = self.new_conn()
        records = [self.spawn(0), self.stop(1801), self.spawn(0, agent_id="y"), self.stop(60, agent_id="y")]
        imp.write_import(conn, build(records))
        rows = conn.execute("SELECT id, suspect FROM children ORDER BY id").fetchall()
        self.assertEqual(rows, [("x", 1), ("y", 0)])

    def test_should_report_the_suspect_count_when_summarizing(self):
        records = [self.spawn(0), self.stop(1801), self.spawn(0, agent_id="y"), self.stop(60, agent_id="y")]
        line = [l for l in imp.report(build(records)) if l.startswith("children end sources")][0]
        self.assertIn(" suspect=1 ", line + " ")


class Schema(TempDirCase):
    V5_CHILDREN = (
        "CREATE TABLE children (session TEXT NOT NULL, id TEXT NOT NULL, label TEXT NOT NULL,"
        " start INTEGER NOT NULL, end INTEGER NOT NULL, PRIMARY KEY (session, id));"
        "INSERT INTO children VALUES ('s', 'old', 'n', 1, 2); PRAGMA user_version = 5;"
    )

    def version(self, conn):
        return conn.execute("PRAGMA user_version").fetchone()[0]

    def test_should_create_version_6_when_the_database_is_new(self):
        conn = self.new_conn()
        columns = [row[1] for row in conn.execute("PRAGMA table_info(children)")]
        self.assertIn("suspect", columns)
        self.assertEqual(self.version(conn), 6)

    def test_should_add_the_column_and_keep_rows_when_the_database_is_version_5(self):
        conn = sqlite3.connect(self.dir / "v5.sqlite")
        self.addCleanup(conn.close)
        conn.executescript(self.V5_CHILDREN)
        imp.create_schema(conn)
        imp.create_schema(conn)
        self.assertEqual(conn.execute("SELECT id, suspect FROM children").fetchall(), [("old", 0)])
        self.assertEqual(self.version(conn), 6)

    def test_should_not_lower_the_version_when_the_database_is_newer(self):
        conn = self.new_conn()
        conn.execute("PRAGMA user_version = 7")
        imp.create_schema(conn)
        self.assertEqual(self.version(conn), 7)


class Usage(unittest.TestCase):
    def usage(self, seconds, **fields):
        base = {"session_id": "s", "pid": 4, "agent": "claude", "model": "m"}
        return rec(seconds, "usage_sample", **{**base, **fields})

    def test_should_keep_highest_revision_when_message_repeats(self):
        records = [self.usage(1, provider_message_id="m1", usage_revision=3, tok_out=30),
                   self.usage(2, provider_message_id="m1", usage_revision=10**20, tok_out=99),
                   self.usage(3, provider_message_id="m1", usage_revision=5, tok_out=50)]
        rows = build(records)["usage"]
        self.assertEqual([r["output"] for r in rows], [99])

    def test_should_key_claude_by_provider_message_when_both_ids_present(self):
        row = build([self.usage(1, provider_message_id="pm", usage_event_id="ev")])["usage"][0]
        self.assertEqual(row["message"], "pm")

    def test_should_key_codex_and_pi_by_event_id_when_provider_id_present(self):
        records = [self.usage(1, agent="codex", provider_message_id="pm", usage_event_id="e1"),
                   self.usage(2, agent="pi", usage_event_id="e2")]
        self.assertEqual(sorted(r["message"] for r in build(records)["usage"]), ["e1", "e2"])

    def test_should_synthesize_message_when_both_ids_absent(self):
        rows = build([self.usage(1, tok_in=8, tok_out=2)])["usage"]
        self.assertEqual(len(rows), 1)
        self.assertRegex(rows[0]["message"], r"^go:[0-9a-f]{24}$")
        again = build([self.usage(1, tok_in=8, tok_out=2)])["usage"]
        self.assertEqual(rows[0]["message"], again[0]["message"])

    def test_should_collapse_duplicates_when_idless_samples_identical(self):
        records = [self.usage(1, tok_in=8), self.usage(1, tok_in=8)]
        self.assertEqual(len(build(records)["usage"]), 1)

    def test_should_keep_separate_rows_when_idless_samples_differ(self):
        records = [self.usage(1, tok_in=8), self.usage(2, tok_in=8), self.usage(1, tok_in=9),
                   self.usage(1, tok_in=8, model="other")]
        self.assertEqual(len(build(records)["usage"]), 4)

    def test_should_subtract_cache_from_input_when_codex(self):
        row = build([self.usage(1, agent="codex", usage_event_id="e", tok_in=100, tok_cache_read=60,
                                tok_cache_create=10)])["usage"][0]
        self.assertEqual(row["input"], 30)

    def test_should_floor_input_at_zero_when_codex_cache_exceeds_input(self):
        row = build([self.usage(1, agent="codex", usage_event_id="e", tok_in=5, tok_cache_read=60)])["usage"][0]
        self.assertEqual(row["input"], 0)

    def test_should_keep_input_when_claude_or_pi(self):
        records = [self.usage(1, usage_event_id="a", tok_in=100, tok_cache_read=60),
                   self.usage(2, agent="pi", usage_event_id="b", tok_in=100, tok_cache_read=60)]
        self.assertEqual([r["input"] for r in build(records)["usage"]], [100, 100])

    def test_should_zero_tokens_when_fields_missing(self):
        row = build([self.usage(1, usage_event_id="e", tok_in=5)])["usage"][0]
        self.assertEqual((row["input"], row["output"], row["cache_read"], row["cache_create"]), (5, 0, 0, 0))

    def test_should_convert_cost_to_micros_when_present(self):
        row = build([self.usage(1, usage_event_id="e", cost={"api_equivalent_usd": 0.0123456})])["usage"][0]
        self.assertEqual(row["cost_micros"], 12346)

    def test_should_store_null_cost_when_null_or_absent_or_negative(self):
        records = [self.usage(1, usage_event_id="a", cost={"api_equivalent_usd": None}),
                   self.usage(2, usage_event_id="b"),
                   self.usage(3, usage_event_id="c", cost={"api_equivalent_usd": -1})]
        self.assertEqual([r["cost_micros"] for r in build(records)["usage"]], [None, None, None])

    def test_should_use_lane_key_when_building_usage_row(self):
        records = [rec(0, "session_label", session_id="s", pid=4, label="x"), self.usage(7, usage_event_id="e")]
        data = build(records)
        self.assertEqual(data["usage"][0]["starttime"], data["agents"][0]["starttime"])
        self.assertEqual(data["usage"][0]["at"], ms(7))


class Cutoff(unittest.TestCase):
    def test_should_truncate_run_when_it_crosses_cutoff(self):
        records = [transition(10, "idle", "working", dur=0), transition(50, "working", "idle"),
                   rec(100, "session_end", session_id="s1", pid=10)]
        self.assertEqual(run_spans(build(records, cutoff=ms(70))), [(ms(10), ms(50), 1), (ms(50), ms(70), 2)])

    def test_should_drop_run_when_it_starts_at_cutoff(self):
        records = [transition(10, "idle", "working", dur=0), transition(50, "working", "idle"),
                   rec(100, "session_end", session_id="s1", pid=10)]
        self.assertEqual(run_spans(build(records, cutoff=ms(50))), [(ms(10), ms(50), 1)])

    def test_should_drop_agent_and_runs_when_observed_after_cutoff(self):
        records = [transition(80, "idle", "working", dur=0), rec(90, "session_end", session_id="s1", pid=10)]
        data = build(records, cutoff=ms(70))
        self.assertEqual((data["agents"], data["runs"]), ([], []))

    def test_should_clamp_ended_at_when_agent_ends_after_cutoff(self):
        records = [rec(10, "session_label", session_id="s1", pid=10, label="x"),
                   rec(100, "session_end", session_id="s1", pid=10)]
        self.assertEqual(build(records, cutoff=ms(70))["agents"][0]["ended_at"], ms(70))

    def test_should_drop_edges_when_at_or_after_cutoff(self):
        records = [rec(10, "activity", to="active"), rec(70, "activity", to="idle"), rec(80, "activity", to="active")]
        self.assertEqual(build(records, cutoff=ms(70))["edges"], [(ms(10), 1)])

    def test_should_ignore_cutoff_for_usage_when_session_not_owned(self):
        records = [rec(100, "usage_sample", session_id="s", pid=1, agent="codex", usage_event_id="e")]
        self.assertEqual(len(build(records, cutoff=ms(70))["usage"]), 1)


class Owned(TempDirCase):
    def test_should_skip_usage_when_session_owned_by_switchboard(self):
        conn = self.new_conn()
        conn.execute("INSERT INTO usage VALUES ('own','m',1,1,1,1,?, 'm',1,1,1,1,NULL)", (OTHER_BOOT,))
        conn.commit()
        records = [rec(1, "usage_sample", session_id="own", pid=1, agent="codex", usage_event_id="e"),
                   rec(2, "usage_sample", session_id="free", pid=1, agent="codex", usage_event_id="e")]
        owned = imp.owned_usage_sessions(conn)
        data = build(records, owned=owned)
        self.assertEqual([r["session"] for r in data["usage"]], ["free"])
        self.assertEqual(data["usage_sessions_skipped"], 1)

    def test_should_not_count_own_imported_rows_as_owned_when_rerun(self):
        conn = self.new_conn()
        records = [rec(2, "usage_sample", session_id="free", pid=1, agent="codex", usage_event_id="e")]
        imp.write_import(conn, build(records))
        self.assertEqual(imp.owned_usage_sessions(conn), set())

    def test_should_read_cutoff_from_non_sentinel_runs_when_present(self):
        conn = self.new_conn()
        conn.execute("INSERT INTO runs VALUES (1,1,?, 's', 500, 600, 1)", (imp.SENTINEL_BOOT,))
        self.assertIsNone(imp.existing_cutoff(conn))
        conn.execute("INSERT INTO runs VALUES (1,1,?, 's', 900, 950, 1)", (OTHER_BOOT,))
        conn.execute("INSERT INTO runs VALUES (1,1,?, 's', 700, 750, 1)", (OTHER_BOOT,))
        self.assertEqual(imp.existing_cutoff(conn), 700)


class Writing(TempDirCase):
    def records(self):
        return [
            rec(0, "session_label", session_id="s1", pid=10, agent="claude", label="f-1", cwd="/a/Proj"),
            transition(10, "idle", "working", dur=0), transition(20, "working", "idle"),
            rec(40, "session_end", session_id="s1", pid=10),
            rec(15, "usage_sample", session_id="s1", pid=10, agent="claude", provider_message_id="m",
                tok_in=1, cost={"api_equivalent_usd": 1.5}),
            rec(12, "subagent_spawn", session_id="s1", pid=10, agent_id="x", agent_type="t"),
            rec(5, "activity", to="active"),
        ]

    def test_should_produce_identical_tables_when_written_twice(self):
        conn = self.new_conn()
        imp.write_import(conn, build(self.records()))
        first = dump(conn)
        imp.write_import(conn, build(self.records()))
        self.assertEqual(first, dump(conn))
        self.assertEqual(len(first["agents"]), 1)
        self.assertEqual(len(first["runs"]), 2)

    def test_should_leave_switchboard_rows_untouched_when_importing(self):
        conn = self.new_conn()
        conn.execute("INSERT INTO agents VALUES (1,1,?, 'claude','p','t','x',1,2)", (OTHER_BOOT,))
        conn.execute("INSERT INTO runs VALUES (1,1,?, 'x', 1, 2, 1)", (OTHER_BOOT,))
        conn.execute("INSERT INTO usage VALUES ('x','m',1,1,1,1,?, 'm',1,1,1,1,NULL)", (OTHER_BOOT,))
        conn.commit()
        before = dump(conn)
        imp.write_import(conn, build(self.records()))
        imp.write_import(conn, build(self.records()))
        for table in ("agents", "runs", "usage"):
            kept = [row for row in dump(conn)[table] if OTHER_BOOT in row]
            self.assertEqual(kept, before[table])

    def test_should_write_sentinel_boot_when_importing(self):
        conn = self.new_conn()
        imp.write_import(conn, build(self.records()))
        boots = {row[0] for row in conn.execute("SELECT boot FROM agents UNION SELECT boot FROM runs")}
        self.assertEqual(boots, {imp.SENTINEL_BOOT})


class TzChanges(TempDirCase):
    def stamped(self, text):
        return imp.parse_line(json.dumps({"ts": text, "type": "activity", "to": "active"}))

    def test_should_emit_row_when_offset_changes_only(self):
        records = [self.stamped("2026-10-20T00:00:00-07:00"), self.stamped("2026-10-20T08:00:00Z"),
                   self.stamped("2026-10-20T02:00:00-07:00"), self.stamped("2026-10-20T05:00:00-05:00"),
                   self.stamped("2026-10-20T06:00:00-05:00")]
        changes = build(records)["tz_changes"]
        self.assertEqual([(c["at"], c["offset_seconds"]) for c in changes],
                         [(imp.parse_ts("2026-10-20T00:00:00-07:00"), -25200),
                          (imp.parse_ts("2026-10-20T05:00:00-05:00"), -18000)])
        self.assertEqual(changes[0]["name"], "America/Los_Angeles")

    def test_should_emit_nothing_when_only_zulu_timestamps(self):
        self.assertEqual(build([rec(1, "activity", to="active")])["tz_changes"], [])

    def test_should_skip_rows_at_or_after_cutoff(self):
        records = [self.stamped("2026-10-20T00:00:00-07:00"), self.stamped("2026-10-20T03:00:00-05:00")]
        cutoff = imp.parse_ts("2026-10-20T03:00:00-05:00")
        self.assertEqual(len(build(records, cutoff=cutoff)["tz_changes"]), 1)

    def test_should_not_duplicate_rows_when_already_present(self):
        conn = self.new_conn()
        conn.execute("INSERT INTO tz_changes VALUES (?, -25200, 'America/Los_Angeles')",
                     (imp.parse_ts("2026-10-20T00:00:00-07:00"),))
        conn.commit()
        imp.write_import(conn, build([self.stamped("2026-10-20T00:00:00-07:00")]))
        imp.write_import(conn, build([self.stamped("2026-10-20T00:00:00-07:00")]))
        self.assertEqual(conn.execute("SELECT count(*) FROM tz_changes").fetchone()[0], 1)


class Reading(TempDirCase):
    def test_should_count_and_skip_when_lines_malformed_or_blank(self):
        good = json.dumps({"ts": iso(1), "type": "activity", "to": "active"})
        (self.dir / "a.jsonl").write_text(
            "\n".join([good, "", "   ", "{not json", "[1]", '{"ts":"bad","type":"x"}', '{"ts":"%s"}' % iso(2), good]) + "\n")
        records, stats = imp.read_records(self.dir)
        self.assertEqual(len(records), 2)
        self.assertEqual((stats["lines"], stats["malformed"], stats["blank"]), (6, 4, 2))

    def test_should_only_read_jsonl_files_when_other_files_present(self):
        good = json.dumps({"ts": iso(1), "type": "activity", "to": "active"}) + "\n"
        for name in ("a.jsonl", "b.jsonl.bak-old", ".hidden.jsonl", "claude-usage-cursors-v1.json"):
            (self.dir / name).write_text(good)
        records, stats = imp.read_records(self.dir)
        self.assertEqual((len(records), stats["files"]), (1, 1))


class Cli(TempDirCase):
    def source(self):
        source = self.dir / "src"
        source.mkdir()
        lines = [{"ts": iso(0), "type": "session_label", "session_id": "s", "pid": 1, "agent": "claude", "label": "x"},
                 {"ts": iso(5), "type": "activity", "to": "active"}]
        (source / "a.jsonl").write_text("\n".join(json.dumps(l) for l in lines) + "\n")
        return source

    def test_should_write_nothing_when_dry_run(self):
        db = self.dir / "dry.sqlite"
        self.assertEqual(quiet_main(["--db", str(db), "--source", str(self.source()), "--dry-run"]), 0)
        self.assertFalse(db.exists())

    def test_should_not_alter_existing_db_when_dry_run(self):
        conn = self.new_conn("existing.sqlite")
        conn.commit()
        quiet_main(["--db", str(self.dir / "existing.sqlite"), "--source", str(self.source()), "--dry-run"])
        self.assertEqual(conn.execute("SELECT count(*) FROM agents").fetchone()[0], 0)

    def test_should_write_rows_when_not_dry_run(self):
        db = self.dir / "real.sqlite"
        quiet_main(["--db", str(db), "--source", str(self.source())])
        conn = sqlite3.connect(db)
        self.addCleanup(conn.close)
        self.assertEqual(conn.execute("SELECT count(*) FROM agents").fetchone()[0], 1)
        self.assertEqual(conn.execute("SELECT count(*) FROM activity_edges").fetchone()[0], 1)


if __name__ == "__main__":
    unittest.main()
