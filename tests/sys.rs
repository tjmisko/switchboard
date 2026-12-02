mod common;
use switchboard::sys;
use std::os::unix::fs::MetadataExt;
use switchboard::process;
use std::io::{BufRead, BufReader};
use std::os::unix::process::CommandExt;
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

const PTY_CHILD: &str = "import os, pty, fcntl, termios, time
_, slave = pty.openpty()
parent = os.getpid()
if os.fork() == 0:
    os.setsid()
    fcntl.ioctl(slave, termios.TIOCSCTTY, 0)
    print(os.getpid(), os.ttyname(slave), flush=True)
    while os.getppid() == parent:
        time.sleep(0.2)
    os._exit(0)
time.sleep(120)
";

#[test]
fn should_match_the_slave_device_when_the_child_has_a_controlling_pty() {
    let mut holder = Command::new("/usr/bin/python3")
        .args(["-c", PTY_CHILD])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(holder.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let (pid, slave) = line.trim().split_once(' ').unwrap();
    let stat = sys::stat(pid.parse().unwrap()).unwrap().unwrap();
    let expected = std::fs::metadata(slave).unwrap().rdev() as i32;
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert_ne!(stat.tty, 0);
    assert_eq!(stat.tty, expected);
    assert_eq!(sys::tty_path(stat.tty).as_deref(), Some(std::path::Path::new(slave)));
}

#[test]
fn should_report_no_tty_when_the_child_started_a_new_session() {
    let mut command = Command::new("sleep");
    command.arg("30").stdin(Stdio::null());
    // SAFETY: the hook only calls setsid, which is async-signal-safe, so it may run between fork and exec.
    unsafe {
        command.pre_exec(|| rustix::process::setsid().map(|_| ()).map_err(Into::into));
    }
    let mut child = command.spawn().unwrap();
    let stat = sys::stat(child.id() as i32).unwrap().unwrap();
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(stat.tty, 0);
}

#[test]
fn should_report_a_dead_lifetime_when_the_child_is_an_unreaped_zombie() {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id() as i32;
    let first = sys::stat(pid).unwrap().unwrap();
    let key = process::ProcessKey { pid, starttime: first.starttime, boot: sys::boot_id() };
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while sys::stat(pid).unwrap().is_some_and(|stat| stat.state != sys::ProcState::Zombie) {
        assert!(std::time::Instant::now() < deadline, "child never exited");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(process::definitely_dead(key));
    child.wait().unwrap();
}

#[test]
fn should_read_the_init_process_when_it_is_not_ours() {
    assert!(sys::stat(1).unwrap().is_some());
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
    assert!(sys::processes().iter().any(|stat| stat.pid == me()));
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
    let starttime = sys::stat(pid).unwrap().unwrap().starttime;
    child.wait().unwrap();
    assert!(sys::watch_exit(pid, starttime).is_none());
}

#[tokio::test]
async fn should_refuse_or_fire_a_watch_when_the_child_is_an_unreaped_zombie() {
    let mut child = Command::new("true").spawn().unwrap();
    let pid = child.id() as i32;
    let starttime = sys::stat(pid).unwrap().unwrap().starttime;
    std::thread::sleep(Duration::from_millis(200));
    let watch = sys::watch_exit(pid, starttime);
    if let Some(watch) = &watch {
        let ready = tokio::time::timeout(Duration::from_secs(1), watch.readable()).await;
        assert!(ready.is_ok_and(|ready| ready.is_ok()));
    }
    child.wait().unwrap();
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
    std::thread::spawn(|| {
        sys::lower_thread_priority();
        #[cfg(target_os = "macos")]
        {
            // SAFETY: this matches the declaration in <pthread/qos.h>.
            unsafe extern "C" {
                fn pthread_get_qos_class_np(thread: libc::pthread_t, class: *mut u32, relative: *mut i32) -> i32;
            }
            let (mut class, mut relative) = (0u32, 0i32);
            // SAFETY: `pthread_self` is the live calling thread and both out-pointers are local integers.
            let result = unsafe { pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative) };
            assert_eq!((result, class), (0, 0x11));
        }
    })
    .join()
    .unwrap();
}

#[test]
fn should_round_trip_every_state_through_its_letter() {
    for letter in "RSDZTtXKWPI".chars() {
        assert_eq!(sys::ProcState::from_char(letter).unwrap().to_char(), letter);
    }
    assert_eq!(sys::ProcState::from_char('?'), None);
}

#[cfg(target_os = "macos")]
#[test]
fn should_match_the_start_time_ps_reports_when_reading_a_child_stat() {
    let mut child = sleeper();
    let stat = sys::stat(child.id() as i32).unwrap().unwrap();
    let lstart = Command::new("/bin/ps").args(["-o", "lstart=", "-p", &child.id().to_string()]).env("TZ", "UTC").env("LC_ALL", "C").output().unwrap();
    let lstart = String::from_utf8_lossy(&lstart.stdout).trim().to_owned();
    let date = Command::new("/bin/date").args(["-j", "-f", "%a %b %e %T %Y", &lstart, "+%s"]).env("TZ", "UTC").env("LC_ALL", "C").output().unwrap();
    let ps_seconds: u64 = String::from_utf8_lossy(&date.stdout).trim().parse().unwrap();
    let ours = stat.starttime / 1_000_000;
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(ours.abs_diff(ps_seconds) <= 1, "ours {ours} ps {ps_seconds} from {lstart}");
}

#[cfg(target_os = "macos")]
fn pids(list: &[i32]) -> std::collections::HashSet<i32> {
    list.iter().copied().collect()
}

#[cfg(target_os = "macos")]
#[test]
fn should_report_the_pid_when_it_holds_a_tcp_listener() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    assert_eq!(sys::listening(&[me()]), pids(&[me()]));
    drop(listener);
}

#[cfg(target_os = "macos")]
#[test]
fn should_report_the_pid_when_it_holds_a_unix_listener() {
    let dir = common::scratch_dir(format!("sb-listen-{}", me()));
    let listener = std::os::unix::net::UnixListener::bind(dir.join("s.sock")).unwrap();
    assert_eq!(sys::listening(&[me()]), pids(&[me()]));
    drop(listener);
}

#[cfg(target_os = "macos")]
#[test]
fn should_not_report_the_pid_when_a_tcp_socket_is_connected_but_not_listening() {
    let child = Command::new("python3")
        .args(["-I", "-c", "import socket, time\ns = socket.socket()\ns.bind(('127.0.0.1', 0))\ns.listen()\nprint(s.getsockname()[1], flush=True)\ntime.sleep(30)\n"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn();
    let mut child = child.unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let client = std::net::TcpStream::connect(("127.0.0.1", line.trim().parse::<u16>().unwrap())).unwrap();
    assert!(sys::listening(&[me()]).is_empty());
    assert_eq!(sys::listening(&[child.id() as i32]), pids(&[child.id() as i32]));
    drop(client);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[cfg(target_os = "macos")]
#[test]
fn should_return_an_empty_set_when_the_pid_does_not_exist() {
    assert!(sys::listening(&[i32::MAX - 1, -1, 0]).is_empty());
}

#[cfg(target_os = "linux")]
fn unix_fixture() -> String {
    std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tmux/unix.txt")).unwrap()
}

#[cfg(target_os = "linux")]
#[test]
fn should_find_only_listening_filesystem_sockets_when_parsing_the_unix_table() {
    let listeners = sys::linux::parse_unix_listeners(&unix_fixture());
    assert_eq!(listeners.len(), 3);
    assert_eq!(listeners[&33036928], std::path::Path::new("/tmp/scrubbed/t.sock"));
    assert_eq!(listeners[&33037001], std::path::Path::new("/tmp/with space/s.sock"));
    assert!(!listeners.contains_key(&33036999));
    assert!(!listeners.contains_key(&33037000));
}

#[cfg(target_os = "linux")]
#[test]
fn should_return_no_listeners_when_the_unix_table_is_malformed() {
    assert!(sys::linux::parse_unix_listeners("").is_empty());
    assert!(sys::linux::parse_unix_listeners("header\nnot a table row\n\n\u{0}\n").is_empty());
}

#[cfg(target_os = "linux")]
const RT_WAITER: &str = "import signal
wanted = signal.SIGRTMIN + 3
signal.pthread_sigmask(signal.SIG_BLOCK, [wanted])
print(int(signal.SIGRTMIN), flush=True)
print(int(signal.sigwait([wanted])), flush=True)
";

#[cfg(target_os = "linux")]
#[test]
fn should_deliver_sigrtmin_plus_the_offset_when_sending_a_real_time_signal_through_a_pidfd() {
    let mut child = Command::new("python3")
        .args(["-I", "-c", RT_WAITER])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let rtmin: i32 = lines.next().unwrap().unwrap().parse().unwrap();
    assert_eq!(rtmin, libc::SIGRTMIN());
    let fd = sys::linux::pidfd_open(child.id() as i32).unwrap();
    sys::linux::pidfd_send_rt_signal(&fd, 3).unwrap();
    let received: i32 = lines.next().unwrap().unwrap().parse().unwrap();
    assert_eq!(received, rtmin + 3);
    child.wait().unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn should_refuse_a_real_time_offset_outside_sigrtmin_to_sigrtmax() {
    let fd = sys::linux::pidfd_open(me()).unwrap();
    let past_max = libc::SIGRTMAX() - libc::SIGRTMIN() + 1;
    for offset in [-1, past_max, i32::MAX, i32::MIN] {
        let error = sys::linux::pidfd_send_rt_signal(&fd, offset).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "offset {offset}");
    }
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[test]
fn should_map_waybar_slots_to_signals_35_through_44_when_linked_against_glibc() {
    assert_eq!(libc::SIGRTMIN() + 1, 35);
    assert!(libc::SIGRTMIN() + 10 <= libc::SIGRTMAX());
}
