mod common;

use serde_json::{Value, json};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
    time::Duration,
};
use switchboard::{
    bar::{Bar, Format, follow},
    config, present, process,
};
use tokio::sync::mpsc;

const SOON: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(600);

fn scratch(name: &str) -> PathBuf {
    common::scratch(format!("switchboard-follow-{}-{name}", std::process::id())).join("live.json")
}

fn write_view(path: &Path, version: u64, publisher: u32, titles: &[&str]) {
    let key = process::key_for_pid(publisher as i32).unwrap();
    let targets: Vec<_> = titles
        .iter()
        .map(|title| {
            json!({"boot":"00000000000000000000000000000001","pid":42,"starttime":100,"title":title,
                "project":"proj","agent":"claude","cwd":"/nonexistent/proj","status":2})
        })
        .collect();
    let view = json!({"version": version, "publisher_pid": key.pid, "publisher_started": key.starttime,
        "publisher_boot": format!("{:032x}", key.boot), "targets": targets});
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    config::atomic(path, view.to_string().as_bytes()).unwrap();
}

struct Follower {
    lines: mpsc::UnboundedReceiver<String>,
    reads: Arc<AtomicUsize>,
}

impl Follower {
    fn start(path: &Path) -> Follower {
        let (tx, lines) = mpsc::unbounded_channel();
        let reads = Arc::new(AtomicUsize::new(0));
        let (path, count) = (path.to_owned(), reads.clone());
        tokio::spawn(async move {
            let read = |path: &Path| {
                count.fetch_add(1, Relaxed);
                present::read(path)
            };
            follow::run(&path, Bar::default(), read, |line| {
                tx.send(line.to_owned()).map_err(io::Error::other)
            })
            .await
        });
        Follower { lines, reads }
    }

    fn start_slot(path: &Path, slot: usize) -> Follower {
        let (tx, lines) = mpsc::unbounded_channel();
        let path = path.to_owned();
        let bar = Bar {
            format: Format::Json,
            slot: Some(slot),
        };
        tokio::spawn(async move {
            follow::run(&path, bar, present::read, |line| {
                tx.send(line.to_owned()).map_err(io::Error::other)
            })
            .await
        });
        Follower {
            lines,
            reads: Arc::default(),
        }
    }

    async fn line(&mut self, within: Duration) -> Option<Value> {
        let line = tokio::time::timeout(within, self.lines.recv())
            .await
            .ok()??;
        Some(serde_json::from_str(&line).expect("one JSON object per line"))
    }
}

#[tokio::test]
async fn should_print_one_line_when_live_json_is_rewritten() {
    let path = scratch("rewrite");
    write_view(&path, 1, std::process::id(), &["one"]);
    let mut follower = Follower::start(&path);
    let first = follower.line(SOON).await.expect("line at start");
    assert_eq!(first["up"], true);
    assert!(
        first["text"].as_str().unwrap().starts_with("1 agents"),
        "{first}"
    );

    write_view(&path, 2, std::process::id(), &["one", "two"]);
    let second = follower.line(SOON).await.expect("line after the rewrite");
    assert!(
        second["text"].as_str().unwrap().starts_with("2 agents"),
        "{second}"
    );
    assert!(
        follower.line(QUIET).await.is_none(),
        "one rewrite printed twice"
    );
    assert_eq!(follower.reads.load(Relaxed), 2);
}

#[tokio::test]
async fn should_print_nothing_when_a_rewrite_draws_the_same_line() {
    let path = scratch("same");
    write_view(&path, 1, std::process::id(), &["one"]);
    let mut follower = Follower::start(&path);
    follower.line(SOON).await.expect("line at start");
    write_view(&path, 2, std::process::id(), &["one"]);
    assert!(follower.line(QUIET).await.is_none());
    assert_eq!(follower.reads.load(Relaxed), 2);
}

#[tokio::test]
async fn should_print_up_false_within_two_seconds_when_the_publisher_dies() {
    let path = scratch("dies");
    let mut publisher = std::process::Command::new("sleep")
        .arg("60")
        .spawn()
        .unwrap();
    write_view(&path, 1, publisher.id(), &["one"]);
    let mut follower = Follower::start(&path);
    assert_eq!(
        follower.line(SOON).await.expect("line at start")["up"],
        true
    );

    publisher.kill().unwrap();
    publisher.wait().unwrap();
    let down = follower
        .line(SOON)
        .await
        .expect("line after the publisher died");
    assert_eq!(down["up"], false);
    assert!(
        down["text"].as_str().unwrap().starts_with("0 agents"),
        "{down}"
    );
    assert!(
        follower.line(QUIET).await.is_none(),
        "a dead publisher printed twice"
    );
}

#[tokio::test]
async fn should_print_up_false_when_live_json_is_missing_then_up_when_it_appears() {
    let path = scratch("missing");
    let mut follower = Follower::start(&path);
    assert_eq!(
        follower.line(SOON).await.expect("line without a file")["up"],
        false
    );
    write_view(&path, 1, std::process::id(), &["one"]);
    assert_eq!(
        follower.line(SOON).await.expect("line once published")["up"],
        true
    );
}

#[tokio::test]
async fn should_not_read_live_json_when_nothing_changes() {
    let path = scratch("idle");
    write_view(&path, 1, std::process::id(), &["one"]);
    let mut follower = Follower::start(&path);
    follower.line(SOON).await.expect("line at start");
    std::fs::write(path.with_file_name("slot-0.json"), "{}").unwrap();
    assert!(follower.line(QUIET).await.is_none());
    assert_eq!(follower.reads.load(Relaxed), 1);
}

#[tokio::test]
async fn should_skip_a_half_written_file_when_the_rest_follows() {
    let path = scratch("half");
    write_view(&path, 1, std::process::id(), &["one"]);
    let mut follower = Follower::start(&path);
    follower.line(SOON).await.expect("line at start");
    config::atomic(&path, b"{\"version\":").unwrap();
    assert!(
        follower.line(QUIET).await.is_none(),
        "a half-written file printed a line"
    );
    write_view(&path, 3, std::process::id(), &["one", "two"]);
    let whole = follower.line(SOON).await.expect("line once whole");
    assert_eq!(whole["up"], true);
}

#[tokio::test]
async fn should_print_only_its_own_cell_when_following_one_slot() {
    let path = scratch("slot");
    write_view(&path, 1, std::process::id(), &["one"]);
    let mut follower = Follower::start_slot(&path, 1);
    assert_eq!(
        follower.line(SOON).await.expect("empty slot at start"),
        json!({})
    );

    write_view(&path, 2, std::process::id(), &["one", "two"]);
    let second = follower.line(SOON).await.expect("line once the slot fills");
    assert_eq!(second["label"], "proj Two");
    assert_eq!(second["tone"], "idle");

    write_view(&path, 3, std::process::id(), &["three", "two"]);
    assert!(
        follower.line(QUIET).await.is_none(),
        "a change to another slot printed a line"
    );
}
