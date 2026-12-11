//! The part of the `sys` API that Linux and macOS answer the same way: users,
//! file modes, process groups, signals and the bytes of a path.

use std::{
    fs::File,
    io,
    os::fd::OwnedFd,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};
use tokio::io::unix::AsyncFd;

/// The real uid of this process.
pub fn own_uid() -> Option<u32> {
    Some(rustix::process::getuid().as_raw())
}

/// Whether `pid` runs as this process's user; None when its owner cannot be read.
pub fn same_user(pid: i32) -> Option<bool> {
    Some(super::uid(pid)? == rustix::process::getuid().as_raw())
}

/// This process's parent, 0 when it has none.
pub fn parent_pid() -> i32 {
    rustix::process::getppid().map_or(0, |p| p.as_raw_nonzero().get())
}

/// Create `dir` and its parents, then make `dir` private to this user (0700).
pub fn private_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir_all(dir)?;
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
}

/// Create `dir` and its parents; only the ones created here are private (0700).
pub fn private_dirs_create(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Create a new file private to this user (0600); fails if `path` exists.
pub fn private_file(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

/// Open a file for reading without blocking on a FIFO at the path.
pub fn open_nonblocking(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .read(true)
        // The flag's value differs by OS.
        .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
        .open(path)
}

/// Open a terminal for writing without making it the controlling terminal or
/// blocking; refuses one this user does not own.
pub fn open_own_tty(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let tty = std::fs::OpenOptions::new()
        .write(true)
        .custom_flags(
            rustix::fs::OFlags::NOCTTY.bits() as i32 | rustix::fs::OFlags::NONBLOCK.bits() as i32,
        )
        .open(path)?;
    if tty.metadata()?.uid() != rustix::process::getuid().as_raw() {
        return Err(io::Error::other("tty is not ours"));
    }
    Ok(tty)
}

/// The file's identity on its filesystem: the inode.
pub fn file_identity(meta: &std::fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.ino()
}

/// A regular file that someone may execute.
pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn is_socket(kind: &std::fs::FileType) -> bool {
    use std::os::unix::fs::FileTypeExt;
    kind.is_socket()
}

/// The device number of a terminal device, the form `Stat::tty` carries.
pub fn tty_number(path: &str) -> Option<i32> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(path).ok()?.rdev();
    Some(dev as i32)
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

pub fn random_bytes(bytes: &mut [u8]) -> io::Result<()> {
    use std::io::Read;
    File::open("/dev/urandom")?.read_exact(bytes)
}

/// A path's exact bytes, as the wire and the journal carry them.
pub fn path_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

pub fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(std::ffi::OsString::from_vec(bytes.to_vec()))
}

/// A command line run by the shell: `sh -c COMMAND`.
pub fn shell_command(command: &str) -> tokio::process::Command {
    let mut shell = tokio::process::Command::new("sh");
    shell.arg("-c").arg(command);
    shell
}

/// Every process a spawned command starts, so they can be killed together.
pub struct ProcessGroup(Option<rustix::process::Pid>);

impl ProcessGroup {
    /// Kill the whole group at once (SIGKILL). Best effort.
    pub fn kill(&self) {
        if let Some(group) = self.0 {
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
    }
}

/// Spawn `command` as the leader of a new process group.
pub fn spawn_group(
    command: &mut tokio::process::Command,
) -> io::Result<(tokio::process::Child, ProcessGroup)> {
    let child = command.process_group(0).spawn()?;
    let group = child
        .id()
        .and_then(|pid| rustix::process::Pid::from_raw(pid as i32));
    Ok((child, ProcessGroup(group)))
}

/// Spawn `command` in a process group of its own, so the terminal's signals
/// and the daemon's exit do not reach it.
pub fn spawn_detached(command: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    command.process_group(0).spawn()
}

/// Replace this process with `command`; returns only on failure.
pub fn exec(command: &mut std::process::Command) -> io::Error {
    use std::os::unix::process::CommandExt;
    command.exec()
}

/// Resolves on the first SIGINT or SIGTERM.
pub async fn shutdown_signal() {
    let mut term =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = term.recv() => {},
    }
}

pub(super) async fn exited(watch: &AsyncFd<OwnedFd>) -> io::Result<()> {
    watch.readable().await.map(drop)
}
