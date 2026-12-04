mod common;

use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    path::PathBuf,
    process::{Child, Command, Output, Stdio},
};
use switchboard::process::{ProcessKey, key_for_pid};

struct Home {
    dir: PathBuf,
}

impl Home {
    fn new(name: &str) -> Home {
        let dir = common::temp(name);
        std::fs::create_dir_all(dir.join("run")).unwrap();
        std::fs::create_dir_all(dir.join("state")).unwrap();
        Home { dir }
    }

    fn feed_path(&self) -> PathBuf {
        self.dir.join("run/live.json")
    }

    #[cfg(feature = "history")]
    fn history_path(&self) -> PathBuf {
        self.dir.join("state/history.sqlite")
    }

    fn write_feed(&self, publisher: ProcessKey, targets: Vec<Value>) {
        let feed = json!({
            "v": 2, "version": 1, "generated_at": 1, "omitted": 0, "targets": targets,
            "publisher_pid": publisher.pid, "publisher_started": publisher.starttime,
            "publisher_boot": format!("{:032x}", publisher.boot),
        });
        std::fs::write(self.feed_path(), feed.to_string()).unwrap();
    }

    fn write_live(&self, targets: Vec<Value>) {
        self.write_feed(me(), targets);
    }

    fn run(&self, args: &[&str], env: &[(&str, &str)]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_switchboard"))
            .arg("query")
            .args(args)
            .env_clear()
            .env("SWITCHBOARD_RUNTIME_DIR", self.dir.join("run"))
            .env("SWITCHBOARD_STATE_DIR", self.dir.join("state"))
            .env("HOME", &self.dir)
            .envs(env.iter().copied())
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

fn me() -> ProcessKey {
    key_for_pid(std::process::id() as i32).unwrap()
}

fn row(key: ProcessKey, session: &str) -> Value {
    json!({
        "pid": key.pid, "starttime": key.starttime, "boot": format!("{:032x}", key.boot),
        "session": session, "harness": "claude", "agent": "claude",
        "provider": "anthropic", "model": "claude-test", "subagents": [],
    })
}

fn dead_process() -> ProcessKey {
    let mut child = Command::new("true").stdin(Stdio::null()).spawn().unwrap();
    let pid = child.id() as i32;
    let key = key_for_pid(pid);
    child.wait().unwrap();
    key.unwrap_or(ProcessKey {
        pid,
        starttime: 1,
        boot: switchboard::process::boot_id(),
    })
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn json_of(output: &Output) -> Value {
    serde_json::from_str(&stdout(output))
        .unwrap_or_else(|e| panic!("stdout is not json ({e}): {}", stdout(output)))
}

struct Nest {
    shell: Child,
    sleeper: i32,
    shell_pid: i32,
}

impl Nest {
    fn spawn() -> Nest {
        let mut shell = Command::new("sh")
            .args(["-c", "echo $$; sleep 10 & echo $!; wait"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(shell.stdout.take().unwrap()).lines();
        let shell_pid = lines.next().unwrap().unwrap().parse().unwrap();
        let sleeper = lines.next().unwrap().unwrap().parse().unwrap();
        Nest {
            shell,
            sleeper,
            shell_pid,
        }
    }
}

impl Drop for Nest {
    fn drop(&mut self) {
        let _ = self.shell.kill();
        let _ = self.shell.wait();
        let _ = Command::new("kill")
            .arg(self.sleeper.to_string())
            .stderr(Stdio::null())
            .status();
    }
}

#[test]
fn should_reject_an_unknown_argument_when_asking_whoami() {
    let home = Home::new("q-whoami-arg");
    let out = home.run(&["whoami", "--nope"], &[]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(json_of(&out)["v"], 1);
    assert!(json_of(&out)["error"].is_string());
}

#[test]
fn should_reject_a_pid_that_is_missing_or_not_a_number_when_asking_whoami() {
    let home = Home::new("q-whoami-pid");
    for args in [
        &["whoami", "--pid"][..],
        &["whoami", "--pid", "abc"],
        &["whoami", "--pid", "0"],
        &["whoami", "--pid", "-5"],
    ] {
        let out = home.run(args, &[]);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(json_of(&out)["error"].is_string());
    }
}

#[test]
fn should_reject_a_missing_subcommand_when_querying() {
    let home = Home::new("q-no-subcommand");
    let out = home.run(&[], &[]);
    assert_eq!(out.status.code(), Some(2));
    let out = home.run(&["bogus"], &[]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn should_exit_3_with_empty_stdout_when_whoami_finds_nothing() {
    let home = Home::new("q-whoami-none");
    home.write_live(vec![row(dead_process(), "someone-else")]);
    let out = home.run(&["whoami"], &[]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(stdout(&out), "");
}

#[test]
fn should_exit_3_when_env_names_a_session_that_is_not_live() {
    let home = Home::new("q-whoami-env-miss");
    home.write_live(vec![row(dead_process(), "someone-else")]);
    let out = home.run(
        &["whoami"],
        &[
            ("CLAUDE_CODE_SESSION_ID", "unknown"),
            ("CODEX_THREAD_ID", ""),
            ("PI_SESSION_ID", ""),
        ],
    );
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(stdout(&out), "");
}

#[test]
fn should_exit_4_with_empty_stdout_when_live_json_is_missing() {
    let home = Home::new("q-whoami-missing");
    let out = home.run(&["whoami"], &[("CLAUDE_CODE_SESSION_ID", "s")]);
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(stdout(&out), "");
}

#[test]
fn should_exit_4_with_empty_stdout_when_the_publisher_is_gone() {
    let home = Home::new("q-whoami-stale");
    home.write_feed(dead_process(), vec![row(me(), "s")]);
    let out = home.run(&["whoami"], &[]);
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(stdout(&out), "");
}

#[test]
fn should_exit_4_when_the_publisher_pid_was_reused_by_another_process() {
    let home = Home::new("q-whoami-reused");
    let mut publisher = me();
    publisher.starttime += 1;
    home.write_feed(publisher, vec![row(me(), "s")]);
    let out = home.run(&["whoami"], &[]);
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(stdout(&out), "");
}

#[test]
fn should_exit_4_when_the_publisher_booted_before_this_boot() {
    let home = Home::new("q-whoami-boot");
    let mut publisher = me();
    publisher.boot ^= 1;
    home.write_feed(publisher, vec![row(me(), "s")]);
    let out = home.run(&["whoami"], &[]);
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(stdout(&out), "");
}

#[test]
fn should_exit_4_without_panicking_when_live_json_is_malformed() {
    let home = Home::new("q-whoami-malformed");
    for text in [
        "",
        "{",
        "[]",
        "null",
        "{\"v\":2}",
        "{\"v\":2,\"targets\":5}",
        "\u{0}\u{1}garbage",
        "{\"v\":1,\"targets\":[]}",
    ] {
        std::fs::write(home.feed_path(), text).unwrap();
        let out = home.run(&["whoami"], &[]);
        assert_eq!(out.status.code(), Some(4), "{text:?}");
        assert_eq!(stdout(&out), "", "{text:?}");
        assert!(
            !String::from_utf8_lossy(&out.stderr).contains("panicked"),
            "{text:?}"
        );
    }
}

#[test]
fn should_skip_malformed_rows_when_the_rest_of_live_json_is_sound() {
    let home = Home::new("q-whoami-bad-rows");
    home.write_live(vec![
        json!(5),
        json!({"pid": "x"}),
        json!({"pid": me().pid}),
        row(me(), "good"),
    ]);
    let out = home.run(&["whoami"], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(json_of(&out)["session"], "good");
}

#[test]
fn should_answer_with_the_contract_fields_when_a_parent_matches() {
    let home = Home::new("q-whoami-fields");
    let mut target = row(me(), "sess-1");
    target["parent"] = json!("sess-0");
    home.write_live(vec![target]);
    let out = home.run(&["whoami"], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        json_of(&out),
        json!({"v": 1, "harness": "claude", "provider": "anthropic", "model": "claude-test",
            "session": "sess-1", "parent": "sess-0", "subagent": null})
    );
}

#[test]
fn should_answer_null_parent_when_live_json_has_none() {
    let home = Home::new("q-whoami-no-parent");
    home.write_live(vec![row(me(), "sess-1")]);
    let out = home.run(&["whoami"], &[]);
    assert_eq!(json_of(&out)["parent"], Value::Null);
    assert_eq!(json_of(&out)["subagent"], Value::Null);
}

#[test]
fn should_prefer_an_ancestor_to_the_environment_when_both_match() {
    let home = Home::new("q-whoami-ancestor");
    let outer = dead_process();
    home.write_live(vec![row(outer, "outer"), row(me(), "inner")]);
    let out = home.run(&["whoami"], &[("CLAUDE_CODE_SESSION_ID", "outer")]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(json_of(&out)["session"], "inner");
}

#[test]
fn should_pick_the_nearest_ancestor_when_several_match() {
    let home = Home::new("q-whoami-nearest");
    let nest = Nest::spawn();
    let shell = key_for_pid(nest.shell_pid).unwrap();
    home.write_live(vec![row(me(), "outer"), row(shell, "middle")]);
    let out = home.run(
        &["whoami", "--pid", &nest.sleeper.to_string()],
        &[("CLAUDE_CODE_SESSION_ID", "outer")],
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(json_of(&out)["session"], "middle");
}

#[test]
fn should_walk_past_unmatched_ancestors_when_only_a_distant_one_matches() {
    let home = Home::new("q-whoami-distant");
    let nest = Nest::spawn();
    home.write_live(vec![row(me(), "outer")]);
    let out = home.run(&["whoami", "--pid", &nest.sleeper.to_string()], &[]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(json_of(&out)["session"], "outer");
}

#[test]
fn should_fall_back_to_the_environment_when_no_ancestor_matches() {
    let home = Home::new("q-whoami-env");
    home.write_live(vec![row(dead_process(), "from-env")]);
    let out = home.run(&["whoami"], &[("CLAUDE_CODE_SESSION_ID", "from-env")]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(json_of(&out)["session"], "from-env");
}

#[test]
fn should_read_codex_and_pi_ids_when_claudes_is_absent() {
    let home = Home::new("q-whoami-env-others");
    home.write_live(vec![
        row(dead_process(), "codex-1"),
        row(dead_process(), "pi-1"),
    ]);
    let out = home.run(&["whoami"], &[("CODEX_THREAD_ID", "codex-1")]);
    assert_eq!(json_of(&out)["session"], "codex-1");
    let out = home.run(&["whoami"], &[("PI_SESSION_ID", "pi-1")]);
    assert_eq!(json_of(&out)["session"], "pi-1");
}

#[test]
fn should_exit_3_when_the_pid_is_dead_even_if_the_environment_matches() {
    let home = Home::new("q-whoami-dead-pid");
    let gone = dead_process();
    home.write_live(vec![row(me(), "from-env"), row(gone, "ghost")]);
    let out = home.run(
        &["whoami", "--pid", &gone.pid.to_string()],
        &[("CLAUDE_CODE_SESSION_ID", "from-env")],
    );
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(stdout(&out), "");
}

#[test]
fn should_ignore_a_row_with_the_pid_but_another_starttime_when_matching() {
    let home = Home::new("q-whoami-starttime");
    let mut stale = me();
    stale.starttime += 7;
    home.write_live(vec![row(stale, "recycled-pid")]);
    let out = home.run(&["whoami"], &[]);
    assert_eq!(out.status.code(), Some(3));
}

#[test]
fn should_exit_3_when_live_json_has_no_targets() {
    let home = Home::new("q-whoami-empty");
    home.write_live(vec![]);
    let out = home.run(&["whoami"], &[("CLAUDE_CODE_SESSION_ID", "x")]);
    assert_eq!(out.status.code(), Some(3));
    assert_eq!(stdout(&out), "");
}

#[test]
#[ignore = "timing"]
fn should_answer_whoami_within_five_milliseconds_when_live_json_matches() {
    let home = Home::new("q-whoami-timing");
    home.write_live(vec![row(me(), "timed")]);
    let mut times: Vec<std::time::Duration> = (0..30)
        .map(|_| {
            let started = std::time::Instant::now();
            let out = home.run(&["whoami"], &[]);
            let elapsed = started.elapsed();
            assert_eq!(out.status.code(), Some(0));
            elapsed
        })
        .collect();
    times.sort();
    let median = times[times.len() / 2];
    eprintln!("whoami median {median:?}, max {:?}", times.last().unwrap());
    assert!(
        median < std::time::Duration::from_millis(5),
        "median {median:?}"
    );
}

#[cfg(feature = "history")]
mod stored {
    use super::*;

    fn seed(home: &Home) {
        let conn = switchboard::history::open(&home.history_path()).unwrap();
        let boot = vec![7u8; 16];
        conn.execute(
            "INSERT INTO harness_processes (pid, starttime, boot, harness, project, title, session, observed_at) VALUES (4242, 9, ?1, 'claude', 'proj', 'a title', 'sess-db', 2000)",
            [&boot],
        )
        .unwrap();
        conn.execute("INSERT INTO runs (pid, starttime, boot, session, start, end, status) VALUES (4242, 9, ?1, 'sess-db', 1000, 2000, 1)", [&boot]).unwrap();
    }

    #[test]
    fn should_reject_a_session_query_without_an_argument() {
        let home = Home::new("q-session-arg");
        let out = home.run(&["session"], &[]);
        assert_eq!(out.status.code(), Some(2));
        let out = home.run(&["session", "--json"], &[]);
        assert_eq!(out.status.code(), Some(2));
        assert!(json_of(&out)["error"].is_string());
    }

    #[test]
    fn should_reject_list_arguments_that_are_malformed() {
        let home = Home::new("q-list-arg");
        for args in [
            &["list", "--limit", "abc"][..],
            &["list", "--limit"],
            &["list", "--since", "yesterday-ish"],
            &["list", "--bogus", "1"],
        ] {
            let mut full = args.to_vec();
            full.push("--json");
            let out = home.run(&full, &[]);
            assert_eq!(out.status.code(), Some(2), "{args:?}");
            assert!(json_of(&out)["error"].is_string(), "{args:?}");
            assert_eq!(json_of(&out)["v"], 2);
        }
    }

    #[test]
    fn should_report_a_json_error_and_exit_1_when_the_database_is_missing() {
        let home = Home::new("q-session-nodb");
        let out = home.run(&["session", "abc", "--json"], &[]);
        assert_eq!(out.status.code(), Some(1));
        assert!(
            json_of(&out)["error"]
                .as_str()
                .unwrap()
                .contains("not found")
        );
        let out = home.run(&["list"], &[]);
        assert_eq!(out.status.code(), Some(1));
        assert_eq!(stdout(&out), "");
        assert!(String::from_utf8_lossy(&out.stderr).starts_with("error:"));
    }

    #[test]
    fn should_exit_3_when_the_session_is_unknown() {
        let home = Home::new("q-session-unknown");
        seed(&home);
        let out = home.run(&["session", "nope", "--json"], &[]);
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(json_of(&out)["found"], false);
        let out = home.run(&["session", "nope"], &[]);
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(stdout(&out), "");
    }

    #[test]
    fn should_print_stats_as_text_by_default_and_as_json_with_the_flag() {
        let home = Home::new("q-session-found");
        seed(&home);
        let text = home.run(&["session", "sess-db"], &[]);
        assert_eq!(text.status.code(), Some(0));
        assert!(stdout(&text).contains("sess-db"));
        assert!(stdout(&text).contains("proj"));
        let by_process = home.run(&["session", "4242:9", "--json"], &[]);
        assert_eq!(by_process.status.code(), Some(0));
        let value = json_of(&by_process);
        assert_eq!(value["v"], 2);
        assert_eq!(value["session"], "sess-db");
        assert_eq!(value["runs"]["count"], 1);
    }

    #[test]
    fn should_list_sessions_as_text_and_as_json() {
        let home = Home::new("q-list-found");
        seed(&home);
        let out = home.run(&["list", "--json"], &[]);
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(json_of(&out)["sessions"][0]["session"], "sess-db");
        let out = home.run(
            &["list", "--harness", "claude", "--since", "1970-01-01"],
            &[],
        );
        assert!(stdout(&out).contains("sess-db"));
        let out = home.run(&["list", "--harness", "codex"], &[]);
        assert_eq!(out.status.code(), Some(0));
        assert!(stdout(&out).contains("no sessions"));
    }

    #[test]
    fn should_report_a_json_error_when_a_status_filter_is_unknown() {
        let home = Home::new("q-list-status");
        seed(&home);
        let out = home.run(&["list", "--status", "sleepy", "--json"], &[]);
        assert_eq!(out.status.code(), Some(1));
        assert!(json_of(&out)["error"].as_str().unwrap().contains("sleepy"));
    }

    #[test]
    fn should_fall_back_to_the_database_when_live_json_lacks_the_session() {
        let home = Home::new("q-whoami-db");
        seed(&home);
        home.write_live(vec![row(dead_process(), "someone-else")]);
        let out = home.run(&["whoami"], &[("CLAUDE_CODE_SESSION_ID", "sess-db")]);
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(json_of(&out)["session"], "sess-db");
    }

    #[test]
    fn should_exit_3_within_100_ms_when_the_history_database_is_locked() {
        let home = Home::new("q-whoami-db-locked");
        seed(&home);
        let holder = rusqlite::Connection::open(home.history_path()).unwrap();
        holder
            .pragma_update(None, "journal_mode", "DELETE")
            .unwrap();
        holder.execute_batch("BEGIN EXCLUSIVE").unwrap();
        home.write_live(vec![row(dead_process(), "someone-else")]);
        let started = std::time::Instant::now();
        let out = home.run(&["whoami"], &[("CLAUDE_CODE_SESSION_ID", "sess-db")]);
        let elapsed = started.elapsed();
        assert_eq!(out.status.code(), Some(3));
        assert_eq!(stdout(&out), "");
        assert!(
            elapsed < std::time::Duration::from_millis(100),
            "took {elapsed:?}"
        );
    }

    #[test]
    fn should_give_up_on_a_locked_database_within_its_busy_budget() {
        let home = Home::new("q-busy-budget");
        seed(&home);
        let holder = rusqlite::Connection::open(home.history_path()).unwrap();
        holder
            .pragma_update(None, "journal_mode", "DELETE")
            .unwrap();
        holder.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let started = std::time::Instant::now();
        let opened = switchboard::history::query::open_read_only_within(
            &home.history_path(),
            std::time::Duration::from_millis(50),
        );
        let elapsed = started.elapsed();
        assert!(opened.is_err());
        assert!(
            elapsed >= std::time::Duration::from_millis(50),
            "took {elapsed:?}"
        );
        assert!(
            elapsed < std::time::Duration::from_millis(100),
            "took {elapsed:?}"
        );
    }

    #[test]
    fn should_open_a_database_whose_lock_clears_within_the_busy_budget() {
        let home = Home::new("q-busy-clears");
        seed(&home);
        let holder = rusqlite::Connection::open(home.history_path()).unwrap();
        holder
            .pragma_update(None, "journal_mode", "DELETE")
            .unwrap();
        holder.execute_batch("BEGIN EXCLUSIVE").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            holder.execute_batch("COMMIT").unwrap();
        });
        let opened = switchboard::history::query::open_read_only_within(
            &home.history_path(),
            std::time::Duration::from_secs(2),
        );
        release.join().unwrap();
        assert!(opened.is_ok(), "{:?}", opened.err());
    }

    #[test]
    fn should_not_use_the_database_when_a_pid_is_given() {
        let home = Home::new("q-whoami-db-pid");
        seed(&home);
        home.write_live(vec![row(dead_process(), "someone-else")]);
        let out = home.run(
            &["whoami", "--pid", &std::process::id().to_string()],
            &[("CLAUDE_CODE_SESSION_ID", "sess-db")],
        );
        assert_eq!(out.status.code(), Some(3));
    }
}

#[cfg(feature = "history")]
mod v2 {
    use super::*;

    fn seed(home: &Home) {
        let conn = switchboard::history::open(&home.history_path()).unwrap();
        conn.execute_batch(
            "INSERT INTO harness_processes (pid, starttime, boot, harness, cwd, project, title, session, observed_at) VALUES (4242, 9, x'07', 'claude', '/w', 'proj', 't', 'sess-db', 2000);
             INSERT INTO harness_sessions (session, harness, provider, model, parent_session, parent_kind, project, title, first_seen, last_seen) VALUES ('sess-db', 'claude', 'anthropic', 'm', 'sess-up', 'spawn', 'proj', 't', 1000, 2000);
             INSERT INTO bindings (session, pid, starttime, boot, start, end, source) VALUES ('sess-db', 4242, 9, x'07', 1000, 2000, 't');
             INSERT INTO runs (pid, starttime, boot, session, start, end, status) VALUES (4242, 9, x'07', 'sess-db', 1000, 2000, 1);",
        )
        .unwrap();
    }

    #[test]
    fn should_print_v2_fields_by_default_and_v1_with_the_flag() {
        let home = Home::new("q-v2-session");
        seed(&home);
        let v2 = json_of(&home.run(&["session", "sess-db", "--json"], &[]));
        assert_eq!(v2["v"], 2);
        assert_eq!(v2["provider"], "anthropic");
        assert_eq!(v2["parent"], json!({"session": "sess-up", "kind": "spawn"}));
        assert_eq!(v2["cwd"], "/w");
        let v1 = json_of(&home.run(&["session", "sess-db", "--json", "--v1"], &[]));
        assert_eq!(v1["v"], 1);
        assert!(v1.get("provider").is_none());
        assert!(v1["process"].get("cwd").is_none());
        let text = stdout(&home.run(&["session", "sess-db"], &[]));
        assert!(text.contains("anthropic"));
        assert!(text.contains("sess-up"));
    }

    #[test]
    fn should_filter_the_list_by_provider_and_reject_it_under_v1() {
        let home = Home::new("q-v2-list");
        seed(&home);
        let hit = json_of(&home.run(&["list", "--provider", "anthropic", "--json"], &[]));
        assert_eq!(hit["v"], 2);
        assert_eq!(hit["sessions"][0]["session"], "sess-db");
        let miss = json_of(&home.run(&["list", "--provider", "openai", "--json"], &[]));
        assert_eq!(miss["sessions"].as_array().unwrap().len(), 0);
        let v1 = home.run(&["list", "--v1", "--json"], &[]);
        assert_eq!(json_of(&v1)["v"], 1);
        assert!(json_of(&v1)["sessions"][0].get("provider").is_none());
        let rejected = home.run(&["list", "--v1", "--provider", "anthropic", "--json"], &[]);
        assert_eq!(rejected.status.code(), Some(2));
        assert_eq!(json_of(&rejected)["v"], 1);
    }

    #[test]
    fn should_keep_whoami_errors_at_v1() {
        let home = Home::new("q-v2-whoami");
        let out = home.run(&["whoami", "--bogus"], &[]);
        assert_eq!(json_of(&out)["v"], 1);
    }
}
