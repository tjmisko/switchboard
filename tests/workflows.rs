mod common;

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use switchboard::model::status::Status;
use switchboard::{
    Harness, Process, Switchboard,
    model::events::{Action, ChildObservation, Event, EventKind, Hook},
    model::live::{LiveView, Target},
    scan::Scanner,
};

const RUN: &str = "wf_x";

struct Fixture {
    dir: PathBuf,
    session: PathBuf,
    board: Switchboard,
    targets: Vec<Target>,
}

impl Fixture {
    fn new(tag: &str) -> Self {
        let dir = common::scratch(format!("switchboard-wf-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let session = dir.join("-tmp-project/session");
        std::fs::create_dir_all(&session).unwrap();
        let p = Process {
            pid: 42,
            ppid: 1,
            tty: 1,
            harness: Harness::Claude,
            cwd: Some("/tmp/project".into()),
            state: switchboard::sys::ProcState::Sleeping,
            starttime: 1,
            boot: 1,
            parent: None,
        };
        let key = p.process_key();
        let mut board = Switchboard::new();
        board.apply(Event {
            at: 1,
            kind: EventKind::ProcessDetect(p),
        });
        board.apply(Event {
            at: 2,
            kind: EventKind::Hook(Hook {
                key: Some(key.into()),
                session: "session".into(),
                writer: "".into(),
                correlation: None,
                action: Action::RunEnd,
                user_input: false,
                label: None,
                tool: None,
                hint: false,
                model: None,
                provider: None,
                agent_type: None,
            }),
        });
        let targets = LiveView::new(&board, 1, 2).targets;
        Self {
            dir,
            session,
            board,
            targets,
        }
    }

    fn run_dir(&self, run: &str) -> PathBuf {
        self.session.join("subagents/workflows").join(run)
    }

    fn snapshot(&self, run: &str) -> PathBuf {
        self.session.join("workflows").join(format!("{run}.json"))
    }

    fn write(&self, path: &Path, body: &str, secs: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
        set_mtime(path, secs);
    }

    fn agent(&self, run: &str, name: &str, secs: u64) {
        let path = self.run_dir(run).join(format!("agent-{name}.jsonl"));
        self.write(&path, "{}\n", secs);
    }

    fn journal(&self, run: &str, body: &str, secs: u64) {
        self.write(&self.run_dir(run).join("journal.jsonl"), body, secs);
    }

    fn finish(&self, run: &str, status: &str, secs: u64) {
        let body = format!("{{\"status\":\"{status}\"}}");
        self.write(&self.snapshot(run), &body, secs);
    }

    fn probe(&self, scanner: &mut Scanner) -> Vec<switchboard::model::workflows::Run> {
        self.probe_at(scanner, 100)
    }

    fn probe_at(&self, scanner: &mut Scanner, at: i64) -> Vec<switchboard::model::workflows::Run> {
        scanner
            .workflows(&self.dir, &self.targets, at)
            .into_iter()
            .map(|e| match e.kind {
                EventKind::WorkflowObserved { run, .. } => run,
                other => panic!("unexpected event {other:?}"),
            })
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const BASE: u64 = 1_700_000_000;

fn set_mtime(path: &Path, secs: u64) {
    let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(BASE + secs))
        .unwrap();
}

fn ms(secs: u64) -> i64 {
    (BASE + secs) as i64 * 1000
}

#[test]
fn should_report_the_workflow_separately_when_the_run_dir_has_agent_transcripts_and_no_snapshot() {
    let f = Fixture::new("live");
    f.journal(RUN, "{\"type\":\"launched\"}\n", 10);
    f.agent(RUN, "a", 30);
    f.agent(RUN, "b", 20);
    let found = f.probe(&mut Scanner::default());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, RUN);
    assert_eq!(found[0].session, "session");
    assert_eq!(found[0].start, ms(10));
    assert_eq!(found[0].last_activity, ms(30));
    assert_eq!(found[0].end, None);
}

#[test]
fn should_track_live_worker_and_journal_completion_without_another_transcript_write() {
    let mut f = Fixture::new("live-worker");
    let mut scanner = Scanner::default();
    scanner.scan(&f.dir, &f.targets, ms(5));
    scanner.take_backfills();
    f.journal(RUN, "{\"type\":\"started\",\"agentId\":\"worker\",\"label\":\"impl:task\",\"phase\":\"Implement\"}\n", 10);
    let transcript = f.run_dir(RUN).join("agent-worker.jsonl");
    f.write(
        &transcript,
        &format!(
            "{{\"timestamp\":{}}}\n{{\"timestamp\":{}}}\n",
            ms(20),
            ms(25)
        ),
        25,
    );
    for event in scanner.workflows(&f.dir, &f.targets, ms(25)) {
        f.board.apply(event);
    }
    let events = scanner.scan(&f.dir, &f.targets, ms(25));
    assert_eq!(events.len(), 1);
    let EventKind::WorkerObserved { child, worker } = &events[0].kind else {
        panic!("worker missing");
    };
    assert_eq!(child.start, ms(20));
    assert_eq!(child.end, None);
    assert_eq!(worker.workflow, RUN);
    assert_eq!(worker.description, "impl:task");
    assert_eq!(worker.phase, "Implement");
    for event in events {
        f.board.apply(event);
    }
    f.journal(RUN, "{\"type\":\"started\",\"agentId\":\"worker\",\"label\":\"impl:task\",\"phase\":\"Implement\"}\n{\"type\":\"result\",\"agentId\":\"worker\"}\n", 30);
    let events = scanner.scan(&f.dir, &f.targets, ms(30));
    assert_eq!(events.len(), 1);
    let EventKind::WorkerObserved { child, .. } = &events[0].kind else {
        panic!("worker missing");
    };
    assert_eq!(child.end, Some(ms(25)));
    for event in events {
        f.board.apply(event);
    }
    let spans = &f.board.agents().next().unwrap().spans;
    assert_eq!(spans.status(), Status::Delegating);
    assert_eq!(spans.children.len(), 1);
    assert!(!spans.children.contains_key(RUN));
}

#[test]
fn should_report_the_run_ended_at_the_snapshot_mtime_when_a_completed_snapshot_is_newer_than_the_journal_and_every_agent_transcript()
 {
    let f = Fixture::new("completed");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 20);
    let mut scanner = Scanner::default();
    assert_eq!(f.probe(&mut scanner).len(), 1);
    f.finish(RUN, "completed", 40);
    let found = f.probe(&mut scanner);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].end, Some(ms(40)));
    assert_eq!(found[0].start, ms(10));
}

#[test]
fn should_keep_the_run_live_when_a_killed_snapshot_is_older_than_the_journal() {
    let f = Fixture::new("resumed");
    f.journal(RUN, "{}\n", 50);
    f.agent(RUN, "a", 45);
    f.finish(RUN, "killed", 30);
    let found = f.probe(&mut Scanner::default());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].end, None);
    assert_eq!(found[0].last_activity, ms(50));
}

#[test]
fn should_report_the_run_ended_when_a_snapshot_is_newer_than_the_journal_but_older_than_the_newest_agent_transcript()
 {
    let f = Fixture::new("agentnewer");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 20);
    let mut scanner = Scanner::default();
    assert_eq!(f.probe(&mut scanner).len(), 1);
    f.finish(RUN, "killed", 30);
    f.agent(RUN, "a", 31);
    let found = f.probe(&mut scanner);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].end, Some(ms(30)));
}

#[test]
fn should_emit_nothing_for_a_terminal_run_the_scanner_never_reported_open() {
    let f = Fixture::new("terminal");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 20);
    f.finish(RUN, "completed", 40);
    let mut scanner = Scanner::default();
    assert!(f.probe(&mut scanner).is_empty());
    assert!(f.probe(&mut scanner).is_empty());
}

#[test]
fn should_emit_nothing_on_a_second_probe_when_nothing_changed() {
    let f = Fixture::new("unchanged");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 20);
    let mut scanner = Scanner::default();
    assert_eq!(f.probe(&mut scanner).len(), 1);
    assert!(f.probe(&mut scanner).is_empty());
    f.agent(RUN, "a", 25);
    let found = f.probe(&mut scanner);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].start, ms(10));
    assert_eq!(found[0].last_activity, ms(25));
}

#[test]
fn should_find_the_live_run_in_a_session_with_more_than_128_historical_agent_metas_across_several_terminal_runs()
 {
    let f = Fixture::new("many");
    for run in 0..4 {
        let id = format!("wf_old{run}");
        f.journal(&id, "{}\n", 10);
        for agent in 0..40 {
            let meta = f
                .run_dir(&id)
                .join(format!("agent-{run}x{agent}.meta.json"));
            f.write(&meta, "{\"agentType\":\"workflow-subagent\"}", 10);
            f.agent(&id, &format!("{run}x{agent}"), 15);
        }
        f.finish(&id, "completed", 20);
    }
    f.journal("wf_live", "{}\n", 100);
    f.agent("wf_live", "z", 110);
    let found = f.probe(&mut Scanner::default());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, "wf_live");
    assert_eq!(found[0].last_activity, ms(110));
}

#[test]
fn should_set_root_status_to_4_after_the_observation_is_applied_and_to_2_after_a_tick_120s_past_last_activity()
 {
    let mut f = Fixture::new("status");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 20);
    let events = f.probe_events();
    assert_eq!(events.len(), 1);
    for event in events {
        f.board.apply(event);
    }
    assert_eq!(
        f.board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
    f.board.apply(Event {
        at: ms(20) + 119_999,
        kind: EventKind::Tick,
    });
    assert_eq!(
        f.board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
    f.board.apply(Event {
        at: ms(20) + 120_000,
        kind: EventKind::Tick,
    });
    assert_eq!(
        f.board.agents().next().unwrap().spans.status(),
        Status::Idle
    );
}

impl Fixture {
    fn probe_events(&self) -> Vec<Event> {
        Scanner::default().workflows(&self.dir, &self.targets, 100)
    }
}

#[test]
fn should_resolve_the_label_from_the_script_name_and_fall_back_to_workflow_when_the_script_is_absent()
 {
    let f = Fixture::new("label");
    f.journal(RUN, "{}\n", 10);
    f.journal("wf_y", "{}\n", 10);
    f.write(
        &f.session.join("workflows/scripts/deep-review-wf_x.js"),
        "",
        5,
    );
    let mut found = f.probe(&mut Scanner::default());
    found.sort_by(|a, b| a.id.cmp(&b.id));
    assert_eq!(found.len(), 2);
    assert_eq!(found[0].label, "deep-review");
    assert_eq!(found[1].label, "workflow");
}

#[test]
fn should_ignore_entries_under_subagents_workflows_that_are_not_wf_directories() {
    let f = Fixture::new("ignore");
    f.journal(RUN, "{}\n", 10);
    f.journal("other_dir", "{}\n", 10);
    f.write(&f.session.join("subagents/workflows/wf_file"), "", 10);
    f.write(&f.session.join("subagents/workflows/notes.txt"), "", 10);
    let found = f.probe(&mut Scanner::default());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].id, RUN);
}

#[test]
fn should_not_read_any_file_contents_when_the_journal_is_invalid_json() {
    let f = Fixture::new("contents");
    f.journal(RUN, "\u{0}not json {{{\n", 10);
    f.agent(RUN, "a", 20);
    f.write(&f.run_dir(RUN).join("agent-a.meta.json"), "][", 20);
    let found = f.probe(&mut Scanner::default());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].end, None);
}

#[test]
fn should_skip_a_run_without_a_snapshot_when_its_newest_activity_is_older_than_30_minutes() {
    let f = Fixture::new("dead");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 20);
    let mut scanner = Scanner::default();
    let now = ms(20) + 30 * 60_000 + 1;
    assert!(f.probe_at(&mut scanner, now).is_empty());
    assert!(f.probe_at(&mut scanner, now + 5000).is_empty());
}

#[test]
fn should_keep_a_quiet_run_without_a_snapshot_live_when_a_long_tool_call_writes_nothing() {
    let f = Fixture::new("quiet");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 20);
    let mut scanner = Scanner::default();
    let now = ms(20) + 7 * 60_000;
    let found = f.probe_at(&mut scanner, now);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].end, None);
    assert_eq!(found[0].last_activity, now);
}

#[test]
fn should_report_a_run_without_a_snapshot_as_live_when_an_agent_transcript_is_fresh_even_though_the_journal_is_old()
 {
    let f = Fixture::new("fresh");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 1000);
    let found = f.probe_at(&mut Scanner::default(), ms(1000) + 5000);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].start, ms(10));
    assert_eq!(found[0].last_activity, ms(1000));
    assert_eq!(found[0].end, None);
}

#[test]
fn should_re_evaluate_a_skipped_dead_run_when_its_journal_mtime_changes() {
    let f = Fixture::new("revive");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 20);
    let mut scanner = Scanner::default();
    assert!(f.probe_at(&mut scanner, ms(2000)).is_empty());
    f.journal(RUN, "{}\n{}\n", 2000);
    f.agent(RUN, "a", 2000);
    let found = f.probe_at(&mut scanner, ms(2000) + 1000);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].last_activity, ms(2000));
    assert_eq!(found[0].end, None);
}

#[test]
fn should_strip_control_characters_from_the_label_when_the_script_name_contains_them() {
    let f = Fixture::new("sanitize");
    f.journal(RUN, "{}\n", 10);
    f.write(
        &f.session
            .join("workflows/scripts/de\u{1b}[31m ep\n_re-view-wf_x.js"),
        "",
        5,
    );
    let found = f.probe(&mut Scanner::default());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].label, "de31mep_re-view");
}

#[test]
fn should_admit_the_live_run_when_the_children_map_is_full_of_stale_children() {
    let mut f = Fixture::new("cap");
    let key = f.targets[0].key;
    for n in 0..128 {
        f.board.apply(Event {
            at: ms(5),
            kind: EventKind::ChildObserved(ChildObservation {
                key,
                session: "session".into(),
                id: format!("a{n}"),
                label: "workflow-subagent".into(),
                start: ms(1),
                last_activity: ms(5),
                end: None,
                blocking: false,
                in_flight: false,
                kind: switchboard::model::events::ChildKind::Plain,
            }),
        });
    }
    assert_eq!(f.board.agents().next().unwrap().spans.children.len(), 128);
    f.journal(RUN, "{}\n", 400);
    f.agent(RUN, "a", 410);
    let events = f.probe_events();
    assert_eq!(events.len(), 1);
    for event in events {
        assert!(f.board.apply(event));
    }
    let spans = &f.board.agents().next().unwrap().spans;
    assert_eq!(spans.children.len(), 128);
    assert!(!spans.children.contains_key(RUN));
    assert!(spans.workflows.contains_key(RUN));
    f.board.apply(Event {
        at: ms(411),
        kind: EventKind::Tick,
    });
    assert_eq!(
        f.board.agents().next().unwrap().spans.status(),
        Status::Delegating
    );
}

#[test]
fn should_request_a_run_backfill_when_the_probe_reports_the_run_terminal() {
    let f = Fixture::new("backfill-request");
    f.journal(RUN, "{}\n", 10);
    f.agent(RUN, "a", 20);
    let mut scanner = Scanner::default();
    assert_eq!(f.probe(&mut scanner).len(), 1);
    assert!(scanner.take_backfills().is_empty());
    f.finish(RUN, "completed", 40);
    assert_eq!(f.probe(&mut scanner).len(), 1);
    let requests = scanner.take_backfills();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].run, Some(f.run_dir(RUN)));
    assert_eq!(requests[0].dir, f.session);
    assert_eq!(requests[0].session, "session");
    assert!(f.probe(&mut scanner).is_empty());
    assert!(scanner.take_backfills().is_empty());
}

#[test]
fn should_restamp_quiet_run_once_a_minute_when_scanned_often() {
    use switchboard::claude::scan::run_activity;
    let real = 1_000_000;
    assert_eq!(run_activity(real, None, real + 30_000), real);
    assert_eq!(run_activity(real, None, real + 90_000), real + 90_000);
    assert_eq!(
        run_activity(real, Some(real + 90_000), real + 120_000),
        real + 90_000
    );
    assert_eq!(
        run_activity(real, Some(real + 90_000), real + 150_000),
        real + 150_000
    );
}

#[test]
fn should_stop_restamping_run_when_quiet_past_the_stall_cap() {
    use switchboard::claude::scan::run_activity;
    let real = 1_000_000;
    let late = real + 30 * 60_000 + 1;
    assert_eq!(run_activity(real, Some(late - 30_000), late), late - 30_000);
    assert_eq!(run_activity(real, Some(real), late + 60_000), real);
}

#[test]
fn should_prefer_real_activity_when_transcripts_advance_past_the_heartbeat() {
    use switchboard::claude::scan::run_activity;
    assert_eq!(
        run_activity(2_000_000, Some(1_500_000), 2_010_000),
        2_000_000
    );
}
