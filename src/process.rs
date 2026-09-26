use crate::Event;
use crate::Harness;
use std::collections::HashSet;
use std::path::PathBuf;
use std::str::FromStr;

#[derive(Debug)]
pub struct Process {
    pub name: String,
    pub pid: i32,
    pub tty: i32,
    pub harness: Harness,
    pub cwd: Option<PathBuf>,
    pub state: procfs::process::ProcState,
    pub starttime: u64,
}

#[derive(Hash, Eq, PartialEq, Clone, Copy, Debug)]
pub struct ProcessKey {
    pid: i32,
    starttime: u64,
}

// See [tty_nr()](#method.tty_nr) to get this value decoded into a (major, minor) tuple
// pub tty_nr: i32,
// The ID of the foreground process group of the controlling terminal of the process.

/// Polling-based provider of process start and stop events for
/// processes associated with Harnesses.
pub async fn poll_processes(tx: tokio::sync::mpsc::Sender<Event>) {
    let mut old_process_set = HashSet::<ProcessKey>::new();
    loop {
        let processes: Vec<Process> = procfs::process::all_processes()
            .expect("Can't read /proc")
            .filter_map(|prc| {
                let prc: procfs::process::Process = prc.ok()?;
                let stat = prc.stat().ok()?;
                let starttime = stat.starttime;
                let harness = Harness::from_str(&stat.comm).ok()?;
                let state = stat.state().ok()?;

                Some(Process {
                    name: stat.comm,
                    pid: stat.pid,
                    tty: stat.tty_nr,
                    harness,
                    cwd: prc.cwd().ok(),
                    state,
                    starttime,
                })
            })
            .collect();

        let mut new_process_set = HashSet::with_capacity(processes.len());

        // Two sets: new processes are detected when no old_process exists
        // with the key, and old processes detected when there are left-over
        // keys in the old set.
        for p in processes {
            let p_key = ProcessKey {
                pid: p.pid,
                starttime: p.starttime,
            };
            new_process_set.insert(p_key);
            if !old_process_set.remove(&p_key) {
                // new process detected (nothing matching in old set)
                tx.send(Event::ProcessStart(p))
                    .await
                    .expect("Failed to send ProcessStart event");
            }
        }

        for k in old_process_set.iter() {
            tx.send(Event::ProcessDeath(*k))
                .await
                .expect("Failed to send ProcessDeath event");
        }
        old_process_set = new_process_set;
        // poll all processes every 100 millis
        tokio::time::sleep(tokio::time::Duration::from_millis(100)).await;
    }
}
