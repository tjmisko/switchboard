#![allow(dead_code, unused_imports)]

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::{AtomicU32, Ordering},
    time::{Duration, Instant},
};

pub mod env;
pub mod imports;
mod scratch;
pub use scratch::{scratch, scratch_dir, scratch_parent};

static COUNTER: AtomicU32 = AtomicU32::new(0);
static DEFAULT_CONFIG: std::sync::Once = std::sync::Once::new();

// Points SWITCHBOARD_CONFIG at an empty file so a test never reads the user's config.
pub fn default_config() {
    DEFAULT_CONFIG.call_once(|| {
        let path = scratch(format!("switchboard-default-{}.config", std::process::id()));
        std::fs::write(&path, "").unwrap();
        // SAFETY: Once holds every other caller until this returns, and the binary reads
        // the environment only through std, which serializes with set_var.
        unsafe { std::env::set_var("SWITCHBOARD_CONFIG", &path) };
    });
}

const SCRIPT: &str = "import os,pty,sys\npid,fd=pty.fork()\nif pid==0:\n    os.execv(sys.argv[1],sys.argv[1:])\nprint(pid,flush=True)\nos.waitpid(pid,0)\n";

pub struct Tool {
    pub dir: PathBuf,
    pub comm: String,
    pub bin: PathBuf,
    lead: Vec<String>,
}

impl Tool {
    pub fn copy_of(source: impl AsRef<Path>) -> Tool {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let comm = format!("sbp{}x{n}", std::process::id() % 1_000_000);
        assert!(comm.len() <= 15);
        let dir = scratch(format!("switchboard-tool-{comm}"));
        std::fs::create_dir_all(&dir).unwrap();
        let bin = dir.join(&comm);
        std::os::unix::fs::symlink(std::fs::canonicalize(source).unwrap(), &bin).unwrap();
        Tool {
            dir,
            comm,
            bin,
            lead: Vec::new(),
        }
    }

    // python3 sleeping in-process: one pid whose comm stays the tool name. /bin/sleep can't
    // be renamed when it is a multicall binary keyed on argv[0] (uutils, busybox).
    pub fn sleep() -> Tool {
        let mut tool = Tool::copy_of(on_path("python3"));
        tool.lead = [
            "-I",
            "-S",
            "-c",
            "import sys,time; time.sleep(float(sys.argv[1]))",
        ]
        .map(String::from)
        .to_vec();
        tool
    }

    pub fn sh() -> Tool {
        Tool::copy_of("/bin/sh")
    }

    pub fn setsid(&self, args: &[&str]) -> Child {
        let child = Command::new("setsid")
            .arg(&self.bin)
            .args(&self.lead)
            .args(args)
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        wait_for_comm(child.id() as i32, &self.comm);
        child
    }
}

impl Drop for Tool {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn on_path(name: &str) -> PathBuf {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .unwrap_or_else(|| panic!("{name} is not on PATH"))
}

pub fn wait_for_comm(pid: i32, comm: &str) {
    let started = Instant::now();
    loop {
        let now = std::fs::read_to_string(format!("/proc/{pid}/comm")).unwrap_or_default();
        if now.trim() == comm {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{pid} never became {comm}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub struct Pty {
    python: Child,
    pub pid: i32,
}

impl Pty {
    pub fn spawn(tool: &Tool, args: &[&str], env: &[(&str, PathBuf)]) -> Pty {
        let mut python = Command::new("python3")
            .args(["-I", "-c", SCRIPT])
            .arg(&tool.bin)
            .args(&tool.lead)
            .args(args)
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .envs(env.iter().map(|(k, v)| (*k, v)))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(python.stdout.as_mut().unwrap())
            .read_line(&mut line)
            .unwrap();
        let pid: i32 = line.trim().parse().unwrap();
        wait_for_comm(pid, &tool.comm);
        Pty { python, pid }
    }

    pub fn signal(&self, signal: rustix::process::Signal) {
        let pid = rustix::process::Pid::from_raw(self.pid).unwrap();
        let _ = rustix::process::kill_process(pid, signal);
    }

    pub fn finish(&mut self) {
        self.signal(rustix::process::Signal::KILL);
        let _ = self.python.wait();
    }

    pub fn wait(&mut self) {
        let _ = self.python.wait();
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.signal(rustix::process::Signal::CONT);
        self.signal(rustix::process::Signal::KILL);
        let _ = self.python.kill();
        let _ = self.python.wait();
    }
}

pub fn temp(name: &str) -> PathBuf {
    let dir = scratch(format!("switchboard-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn within(limit: Duration, mut ready: impl FnMut() -> bool) {
    let started = Instant::now();
    while !ready() {
        assert!(started.elapsed() < limit, "not ready within {limit:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub fn path_of(dir: &Path, name: &str) -> PathBuf {
    dir.join(name)
}

/// A live process owned by another user: pid 1, unless the tests run as root, which owns pid 1
/// in a container. Root starts one under another uid instead.
pub struct Foreign {
    pub pid: i32,
    child: Option<Child>,
}

pub fn foreign_process() -> Foreign {
    use std::os::unix::process::CommandExt;
    if rustix::process::getuid().as_raw() != 0 {
        return Foreign {
            pid: 1,
            child: None,
        };
    }
    let child = Command::new("sleep").arg("60").uid(1).spawn().unwrap();
    Foreign {
        pid: child.id() as i32,
        child: Some(child),
    }
}

impl Drop for Foreign {
    fn drop(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
