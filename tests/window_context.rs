#![cfg(all(feature = "attention", target_os = "linux"))]
mod common;

use std::{
    collections::HashSet,
    os::unix::fs::symlink,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};
use switchboard::{
    model::events::WindowContext,
    window_context::{Active, Resolver, project_root_with},
};

static NEXT: AtomicU32 = AtomicU32::new(0);

struct Tree {
    root: PathBuf,
    proc: PathBuf,
    names: PathBuf,
}

impl Tree {
    fn new() -> Tree {
        let root = common::scratch(format!(
            "switchboard-context-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&root);
        let proc = root.join("proc");
        std::fs::create_dir_all(&proc).unwrap();
        let names = root.join("projects.json");
        Tree { root, proc, names }
    }

    fn repo(&self, name: &str) -> PathBuf {
        let dir = self.root.join(name);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        dir.canonicalize().unwrap()
    }

    fn plain(&self, name: &str) -> PathBuf {
        let dir = self.root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn process(
        &self,
        pid: i32,
        ppid: i32,
        pgrp: i32,
        (tty, tpgid): (i32, i32),
        cwd: Option<&Path>,
        children: &[i32],
    ) {
        let base = self.proc.join(pid.to_string());
        std::fs::create_dir_all(base.join("task").join(pid.to_string())).unwrap();
        std::fs::write(
            base.join("stat"),
            format!("{pid} (a (b) c) S {ppid} {pgrp} {pgrp} {tty} {tpgid} 4194304 100 0 0 0\n"),
        )
        .unwrap();
        let list: Vec<String> = children.iter().map(i32::to_string).collect();
        std::fs::write(
            base.join("task").join(pid.to_string()).join("children"),
            list.join(" "),
        )
        .unwrap();
        if let Some(cwd) = cwd {
            symlink(cwd, base.join("cwd")).unwrap();
        }
    }

    fn gone(&self, pid: i32) {
        std::fs::remove_dir_all(self.proc.join(pid.to_string())).unwrap();
    }

    fn resolver(&self) -> Resolver {
        Resolver::new(self.proc.clone(), Some(vec!["foot".into(), "kitty".into()]))
    }

    fn project(&self) -> impl Fn(&Path) -> Option<PathBuf> + use<> {
        let names = self.names.clone();
        move |cwd| project_root_with(&names, cwd)
    }

    fn foot(&self, pid: i32, shell: i32, tty: i32, fg: i32, cwd: &Path) {
        self.process(pid, 1, pid, (0, 0), None, &[shell]);
        self.process(shell, pid, shell, (tty, fg), Some(cwd), &[]);
    }
}

fn active(address: &str, class: &str, pid: i32) -> Active {
    Active {
        address: address.into(),
        class: class.into(),
        pid,
    }
}

fn context(app: &str, pid: i32, project: Option<&Path>) -> WindowContext {
    WindowContext {
        app: app.into(),
        pid,
        project: project.map(Path::to_path_buf),
    }
}

fn none() -> HashSet<i32> {
    HashSet::new()
}

#[test]
fn should_resolve_the_project_from_the_foreground_process_cwd_when_a_terminal_is_focused() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    let elsewhere = tree.plain("home");
    tree.foot(100, 101, 34816, 202, &elsewhere);
    tree.process(202, 101, 202, (34816, 202), Some(&repo.join("src")), &[]);
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, Some(context("foot", 100, Some(&repo))));
}

#[test]
fn should_resolve_the_shell_cwd_when_the_foreground_process_is_the_shell_itself() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.foot(100, 101, 34816, 101, &repo);
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, Some(context("foot", 100, Some(&repo))));
}

#[test]
fn should_report_no_project_when_the_focused_app_is_a_browser() {
    let tree = Tree::new();
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xb", "org.mozilla.firefox", 900),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, Some(context("org.mozilla.firefox", 900, None)));
}

#[test]
fn should_take_the_terminal_classes_from_the_terminal_table_when_none_are_configured() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.foot(100, 101, 34816, 101, &repo);
    let observe = |class: &str| {
        Resolver::new(tree.proc.clone(), None)
            .observe(
                &active("0xa", class, 100),
                &none(),
                Instant::now(),
                &tree.project(),
            )
            .and_then(|context| context.project)
    };
    for class in [
        "foot",
        "footclient",
        "org.wezfurlong.wezterm",
        "kitty",
        "Alacritty",
    ] {
        assert_eq!(observe(class), Some(repo.clone()), "{class}");
    }
    assert_eq!(observe("org.mozilla.firefox"), None);
}

#[test]
fn should_report_no_project_when_the_cwd_is_outside_every_known_project() {
    let tree = Tree::new();
    let plain = tree.plain("scratchdir");
    tree.foot(100, 101, 34816, 101, &plain);
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, Some(context("foot", 100, None)));
}

#[test]
fn should_not_emit_when_the_context_is_unchanged() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.foot(100, 101, 34816, 101, &repo);
    tree.foot(110, 111, 34817, 111, &repo);
    let mut resolver = tree.resolver();
    let project = tree.project();
    let first = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &project,
    );
    assert!(first.is_some());
    let second = resolver.observe(
        &active("0xb", "foot", 110),
        &none(),
        Instant::now(),
        &project,
    );
    assert_eq!(second, None);
    let browser = resolver.observe(
        &active("0xc", "firefox", 900),
        &none(),
        Instant::now(),
        &project,
    );
    assert_eq!(browser, Some(context("firefox", 900, None)));
    let again = resolver.observe(
        &active("0xd", "firefox", 901),
        &none(),
        Instant::now(),
        &project,
    );
    assert_eq!(again, None);
}

#[test]
fn should_emit_once_when_the_same_address_repeats() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.foot(100, 101, 34816, 101, &repo);
    let mut resolver = tree.resolver();
    let project = tree.project();
    let window = active("0xa", "foot", 100);
    assert!(
        resolver
            .observe(&window, &none(), Instant::now(), &project)
            .is_some()
    );
    for _ in 0..5 {
        assert_eq!(
            resolver.observe(&window, &none(), Instant::now(), &project),
            None
        );
    }
    assert!(!resolver.wants("0xa"));
    assert!(resolver.wants("0xb"));
}

#[test]
fn should_emit_nothing_when_the_window_is_an_agent_route() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.foot(100, 101, 34816, 101, &repo);
    let mut resolver = tree.resolver();
    let agents = HashSet::from([34816]);
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &agents,
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, None);
}

#[test]
fn should_emit_again_when_an_agent_window_comes_between_two_identical_contexts() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.foot(100, 101, 34816, 101, &repo);
    tree.foot(110, 111, 34817, 111, &repo);
    let mut resolver = tree.resolver();
    let project = tree.project();
    let agents = HashSet::from([34817]);
    assert!(
        resolver
            .observe(
                &active("0xa", "foot", 100),
                &none(),
                Instant::now(),
                &project
            )
            .is_some()
    );
    assert_eq!(
        resolver.observe(
            &active("0xb", "foot", 110),
            &agents,
            Instant::now(),
            &project
        ),
        None
    );
    assert!(
        resolver
            .observe(
                &active("0xc", "foot", 100),
                &none(),
                Instant::now(),
                &project
            )
            .is_some()
    );
}

#[test]
fn should_not_panic_or_emit_when_the_foreground_process_exits_between_reads() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.foot(100, 101, 34816, 202, &repo);
    tree.process(202, 101, 202, (34816, 202), Some(&repo), &[]);
    tree.gone(202);
    let mut resolver = tree.resolver();
    let project = tree.project();
    let window = active("0xa", "foot", 100);
    assert_eq!(
        resolver.observe(&window, &none(), Instant::now(), &project),
        None
    );
    assert!(resolver.wants("0xa"));
    tree.process(202, 101, 202, (34816, 202), Some(&repo), &[]);
    assert_eq!(
        resolver.observe(&window, &none(), Instant::now(), &project),
        Some(context("foot", 100, Some(&repo)))
    );
}

#[test]
fn should_not_emit_when_the_whole_window_process_is_gone() {
    let tree = Tree::new();
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, None);
}

#[test]
fn should_scan_for_a_group_member_when_the_group_leader_has_exited() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    let other = tree.repo("beta");
    tree.foot(100, 101, 34816, 202, &other);
    tree.process(203, 101, 202, (34816, 202), Some(&repo), &[]);
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, Some(context("foot", 100, Some(&repo))));
}

#[test]
fn should_reuse_the_scan_result_for_two_seconds_when_the_same_group_is_seen_again() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.foot(100, 101, 34816, 202, &repo);
    tree.process(203, 101, 202, (34816, 202), Some(&repo), &[]);
    let mut resolver = tree.resolver();
    let project = tree.project();
    let start = Instant::now();
    assert!(
        resolver
            .observe(&active("0xa", "foot", 100), &none(), start, &project)
            .is_some()
    );
    tree.gone(203);
    assert_eq!(
        resolver.observe(&active("0xb", "firefox", 900), &none(), start, &project),
        Some(context("firefox", 900, None))
    );
    let cached = resolver.observe(
        &active("0xc", "foot", 100),
        &none(),
        start + Duration::from_secs(1),
        &project,
    );
    assert_eq!(cached, Some(context("foot", 100, Some(&repo))));
    assert_eq!(
        resolver.observe(&active("0xd", "firefox", 900), &none(), start, &project),
        Some(context("firefox", 900, None))
    );
    let expired = resolver.observe(
        &active("0xe", "foot", 100),
        &none(),
        start + Duration::from_secs(3),
        &project,
    );
    assert_eq!(expired, None);
}

#[test]
fn should_resolve_the_project_when_the_cwd_is_a_symlink_into_it() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    let link = tree.root.join("shortcut");
    symlink(repo.join("src"), &link).unwrap();
    tree.foot(100, 101, 34816, 101, &link);
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, Some(context("foot", 100, Some(&repo))));
}

#[test]
fn should_report_no_project_when_the_terminal_has_two_ptys() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.process(100, 1, 100, (0, 0), None, &[101, 111]);
    tree.process(101, 100, 101, (34816, 101), Some(&repo), &[]);
    tree.process(111, 100, 111, (34817, 111), Some(&repo), &[]);
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, Some(context("foot", 100, None)));
}

#[test]
fn should_report_no_project_when_the_terminal_has_no_pty() {
    let tree = Tree::new();
    tree.process(100, 1, 100, (0, 0), None, &[]);
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, Some(context("foot", 100, None)));
}

#[test]
fn should_report_no_project_when_the_foreground_group_is_unset() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    tree.foot(100, 101, 34816, -1, &repo);
    let mut resolver = tree.resolver();
    let got = resolver.observe(
        &active("0xa", "foot", 100),
        &none(),
        Instant::now(),
        &tree.project(),
    );
    assert_eq!(got, None);
}

#[test]
fn should_prefer_a_listed_project_over_the_git_root_when_the_names_file_has_the_path() {
    let tree = Tree::new();
    let repo = tree.repo("alpha");
    let outer = tree.plain("outer");
    let inner = outer.join("inner");
    std::fs::create_dir_all(inner.join("deep")).unwrap();
    std::fs::write(
        &tree.names,
        format!(
            "{{\"projects\": {{\"{}\": {{\"canonical\": \"outer\"}}}}}}",
            outer.display()
        ),
    )
    .unwrap();
    assert_eq!(
        project_root_with(&tree.names, &inner.join("deep")),
        Some(outer)
    );
    assert_eq!(
        project_root_with(&tree.names, &repo.join("src")),
        Some(repo)
    );
}

#[test]
fn should_not_treat_the_home_directory_as_a_project_when_it_holds_a_git_dir() {
    let tree = Tree::new();
    let home = tree.repo("fakehome");
    let sub = home.join("notes");
    std::fs::create_dir_all(&sub).unwrap();
    let got = switchboard::window_context::project_root_under(&tree.names, &sub, Some(&home));
    assert_eq!(got, None);
}

#[test]
fn should_report_no_project_when_the_cwd_does_not_exist() {
    let tree = Tree::new();
    assert_eq!(
        project_root_with(&tree.names, &tree.root.join("missing")),
        None
    );
}

#[test]
#[ignore]
fn should_resolve_a_live_foot_window_within_a_millisecond_when_one_is_running() {
    let Some(pid) = std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<i32>().ok())
        .find(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim() == "foot")
        })
    else {
        eprintln!("no foot process; skipped");
        return;
    };
    let window = active("0xa", "foot", pid);
    let mut times = Vec::new();
    for _ in 0..1000 {
        let mut resolver = Resolver::new("/proc", Some(vec!["foot".into()]));
        let start = Instant::now();
        let got = resolver.observe(&window, &none(), start, &|cwd| {
            switchboard::window_context::project_root(cwd)
        });
        times.push(start.elapsed());
        assert!(got.is_some());
    }
    times.sort();
    eprintln!(
        "resolve: median {:?}, p99 {:?}, max {:?}",
        times[500], times[989], times[999]
    );
    assert!(times[500] < Duration::from_millis(1));
}
