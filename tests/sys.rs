use switchboard::sys;
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};
use std::time::Duration;

fn me() -> i32 {
    std::process::id() as i32
}

fn sleeper() -> std::process::Child {
    Command::new("sleep").arg("30").stdin(Stdio::null()).spawn().unwrap()
}

#[test]
fn should_report_the_parent_and_a_stable_start_when_reading_own_stat() {
    let first = sys::stat(me()).unwrap().unwrap();
    let second = sys::stat(me()).unwrap().unwrap();
    assert_eq!(first.pid, me());
    assert_eq!(first.ppid, rustix::process::getppid().unwrap().as_raw_nonzero().get());
    assert_ne!(first.starttime, 0);
    assert_eq!(first.starttime, second.starttime);
    assert!(!first.comm.is_empty());
}

#[test]
fn should_match_the_tty_device_when_the_test_has_a_controlling_terminal() {
    let Ok(terminal) = std::fs::File::open("/dev/tty") else {
        return;
    };
    let output = Command::new("tty").stdin(terminal).output().unwrap();
    let path = String::from_utf8(output.stdout).unwrap();
    let Ok(meta) = std::fs::metadata(path.trim()) else {
        return;
    };
    assert_eq!(sys::stat(me()).unwrap().unwrap().tty, meta.rdev() as i32);
}

#[test]
fn should_report_no_tty_when_the_process_has_no_controlling_terminal() {
    let mut child = sleeper();
    let stat = sys::stat(child.id() as i32).unwrap().unwrap();
    let detached = std::fs::File::open("/dev/tty").is_err();
    child.kill().unwrap();
    child.wait().unwrap();
    if detached {
        assert_eq!(stat.tty, 0);
    }
}

#[test]
fn should_find_nothing_when_the_pid_belongs_to_a_reaped_child() {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id() as i32;
    child.wait().unwrap();
    assert!(sys::stat(pid).unwrap().is_none());
}

#[test]
fn should_list_own_pid_when_listing_processes() {
    assert!(sys::pids().contains(&me()));
}

#[test]
fn should_give_a_nonzero_stable_id_when_reading_the_boot_identity() {
    assert_ne!(sys::boot_id(), 0);
    assert_eq!(sys::boot_id(), sys::boot_id());
}

#[test]
fn should_contain_the_test_binary_when_reading_own_cmdline() {
    let args = sys::cmdline(me()).unwrap();
    let exe = std::env::current_exe().unwrap();
    let name = exe.file_name().unwrap().to_string_lossy().into_owned();
    assert!(args[0].ends_with(&name), "{args:?}");
}

#[test]
fn should_match_the_working_directory_when_reading_own_cwd() {
    let cwd = sys::cwd(me()).unwrap().canonicalize().unwrap();
    assert_eq!(cwd, std::env::current_dir().unwrap().canonicalize().unwrap());
}

#[test]
fn should_contain_path_when_reading_own_environ() {
    let environ = sys::environ(me()).unwrap();
    assert!(environ.split(|b| *b == 0).any(|entry| entry.starts_with(b"PATH=")));
}

#[test]
fn should_hand_back_the_arguments_of_a_child_when_it_is_running() {
    let mut child = sleeper();
    std::thread::sleep(Duration::from_millis(100));
    let args = sys::cmdline(child.id() as i32);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(args.unwrap(), ["sleep", "30"]);
}

#[tokio::test]
async fn should_signal_the_watch_within_a_second_when_the_process_is_killed() {
    let mut child = sleeper();
    let pid = child.id() as i32;
    let starttime = sys::stat(pid).unwrap().unwrap().starttime;
    let watch = sys::watch_exit(pid, starttime).unwrap();
    child.kill().unwrap();
    let ready = tokio::time::timeout(Duration::from_secs(1), watch.readable()).await;
    child.wait().unwrap();
    assert!(ready.is_ok_and(|ready| ready.is_ok()));
}

#[tokio::test]
async fn should_refuse_a_watch_when_the_pid_is_reaped() {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id() as i32;
    child.wait().unwrap();
    assert!(sys::watch_exit(pid, 1).is_none());
}

#[tokio::test]
async fn should_refuse_a_watch_when_the_start_token_differs() {
    let mut child = sleeper();
    let pid = child.id() as i32;
    let starttime = sys::stat(pid).unwrap().unwrap().starttime;
    let watch = sys::watch_exit(pid, starttime + 1);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(watch.is_none());
}

#[test]
fn should_name_a_directory_when_asking_for_a_runtime_base() {
    if let Some(base) = sys::runtime_base() {
        assert!(base.is_dir());
    }
}

#[test]
fn should_give_a_host_name_when_asking_for_it() {
    assert!(!sys::hostname().is_empty());
}

#[test]
fn should_lower_only_the_calling_thread_when_lowering_priority() {
    std::thread::spawn(sys::lower_thread_priority).join().unwrap();
}

#[test]
fn should_round_trip_every_state_through_its_letter() {
    for letter in "RSDZTtXKWPI".chars() {
        assert_eq!(sys::ProcState::from_char(letter).unwrap().to_char(), letter);
    }
    assert_eq!(sys::ProcState::from_char('?'), None);
}
