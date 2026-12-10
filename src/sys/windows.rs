//! Windows implementation of the `sys` API. A stub for now: it compiles and
//! answers every call with `None`, an empty list or `Unsupported`, as the module
//! contract allows for a capability the OS lacks. The few answers here that are
//! real are marked so.
//!
//! WINDOWS-TODO(W1): the process table (Toolhelp32 snapshot or NtQuerySystemInformation),
//! exits (a process handle awaited on the thread pool), cwd/cmdline/environ (the PEB),
//! owners (token SIDs), Job Objects for process groups and the system RNG.

use super::Stat;
use std::{
    collections::HashSet,
    fs::File,
    io,
    path::{Path, PathBuf},
};

fn unsupported(what: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        format!("{what} is not implemented on Windows yet"),
    )
}

/// WINDOWS-TODO(W1): a process handle opened with SYNCHRONIZE.
pub struct ExitWatch(());

// WINDOWS-TODO(W1): OpenProcess(SYNCHRONIZE) and check the creation time against `starttime`.
pub fn watch_exit(_pid: i32, _starttime: u64) -> Option<ExitWatch> {
    None
}

// WINDOWS-TODO(W1): await the process handle. Never resolves until then: a caller
// treats any completion as "the process exited", so an error here would read as an
// exit. `watch_exit` returns `None`, so no caller holds an `ExitWatch` today.
pub(super) async fn exited(_watch: &ExitWatch) -> io::Result<()> {
    std::future::pending().await
}

// WINDOWS-TODO(W1): Toolhelp32 snapshot; `tty` carries the pid of the pane's root process.
pub fn processes() -> Vec<Stat> {
    Vec::new()
}

// WINDOWS-TODO(W1)
pub fn stat(_pid: i32) -> io::Result<Option<Stat>> {
    Ok(None)
}

// WINDOWS-TODO(W1): Windows has no uid; ownership is `same_user`.
pub fn uid(_pid: i32) -> Option<u32> {
    None
}

pub fn own_uid() -> Option<u32> {
    None
}

// WINDOWS-TODO(W1): compare the process token's user SID with ours.
pub fn same_user(_pid: i32) -> Option<bool> {
    None
}

// WINDOWS-TODO(W1): the parent from the process snapshot.
pub fn parent_pid() -> i32 {
    0
}

// WINDOWS-TODO(W1): read from the process's PEB.
pub fn cwd(_pid: i32) -> Option<PathBuf> {
    None
}

// WINDOWS-TODO(W1): read from the process's PEB and split as CommandLineToArgvW does.
pub fn cmdline(_pid: i32) -> Option<Vec<String>> {
    None
}

// WINDOWS-TODO(W1): read from the process's PEB, as NUL-separated `NAME=value` bytes.
pub fn environ(_pid: i32) -> Option<Vec<u8>> {
    None
}

// WINDOWS-TODO(W1): a per-boot identity, e.g. derived from the boot time. Zero until then
// (an `Err` would panic in `boot_id()`).
//
// W1 constraint: ingest compares `key.boot != boot_id()` to tell a process from one
// that held the same pid before a reboot. With a constant boot id that check no
// longer distinguishes reboots, so `Stat::starttime` on Windows must be the absolute
// process creation time (FILETIME), which differs across boots, or the real boot id
// must land in the same change. Neither may land alone.
pub(super) fn read_boot_id() -> io::Result<String> {
    Ok("00000000-0000-0000-0000-000000000000".into())
}

/// Real: the NetBIOS name Windows puts in every environment.
pub fn hostname() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

/// ConPTY has no tty device.
pub fn tty_path(_tty: i32) -> Option<PathBuf> {
    None
}

pub fn tty_number(_path: &str) -> Option<i32> {
    None
}

// WINDOWS-TODO(W1): SetThreadPriority(THREAD_PRIORITY_LOWEST).
pub fn lower_thread_priority() {}

/// Real: the per-user local application data, so the runtime directory is
/// `%LOCALAPPDATA%\switchboard`, as macOS uses `~/Library/Caches/switchboard`.
pub fn runtime_base() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
}

// WINDOWS-TODO(W1): GetExtendedTcpTable owners.
pub fn listening(_pids: &[i32]) -> HashSet<i32> {
    HashSet::new()
}

// WINDOWS-TODO(W1): the creation time, once `starttime` carries it.
pub fn started_ms(_starttime: u64) -> Option<i64> {
    None
}

/// Real: `%USERPROFILE%`, the Windows home.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

/// The directories a secret may live in: the user's local application data and
/// profile. Unset variables contribute nothing, so with neither set every path is refused.
fn private_roots() -> Vec<PathBuf> {
    ["LOCALAPPDATA", "USERPROFILE"]
        .iter()
        .filter_map(|name| std::env::var_os(name))
        .map(PathBuf::from)
        .collect()
}

// WINDOWS-TODO(W1): owner-only DACL (protected, no inheritance) on directories and files
// created here. Until then a path is accepted only under `%LOCALAPPDATA%` or
// `%USERPROFILE%`, whose inherited ACLs admit this user, SYSTEM and administrators;
// anything else (a shared `SWITCHBOARD_RUNTIME_DIR`, `XDG_RUNTIME_DIR`, `XDG_STATE_HOME`)
// is refused rather than holding secrets under an unknown ACL. The check is lexical:
// it does not resolve junctions or symlinks.
fn require_private_location(path: &Path) -> io::Result<()> {
    if super::is_under_any_root(path, &private_roots()) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "refusing {}: private files on Windows must be under %LOCALAPPDATA% or %USERPROFILE% \
             until owner-only ACLs are implemented",
            path.display()
        ),
    ))
}

pub fn private_dir(dir: &Path) -> io::Result<()> {
    require_private_location(dir)?;
    std::fs::create_dir_all(dir)
}

pub fn private_dirs_create(dir: &Path) -> io::Result<()> {
    require_private_location(dir)?;
    std::fs::create_dir_all(dir)
}

pub fn private_file(path: &Path) -> io::Result<File> {
    require_private_location(path)?;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

/// Opening a file never blocks on Windows.
pub fn open_nonblocking(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// ConPTY has no terminal device to write to.
pub fn open_own_tty(_path: &Path) -> io::Result<File> {
    Err(unsupported("writing to a terminal device"))
}

// WINDOWS-TODO(W1): the file index from GetFileInformationByHandle. Until then the
// stamp compares modification time and length only.
pub fn file_identity(_meta: &std::fs::Metadata) -> u64 {
    0
}

/// Real: Windows marks programs by extension, not by mode.
pub fn is_executable(path: &Path) -> bool {
    let program = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["exe", "com", "bat", "cmd"].contains(&e.to_ascii_lowercase().as_str()));
    program && path.is_file()
}

/// Windows has no socket files.
pub fn is_socket(_kind: &std::fs::FileType) -> bool {
    false
}

// WINDOWS-TODO(W1): BCryptGenRandom or ProcessPrng.
pub fn random_bytes(_bytes: &mut [u8]) -> io::Result<()> {
    Err(unsupported("random bytes"))
}

/// Real: the path's encoded bytes, UTF-8 for any valid path.
pub fn path_bytes(path: &Path) -> &[u8] {
    path.as_os_str().as_encoded_bytes()
}

/// Real: decoded as UTF-8, replacing what is not.
pub fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

// WINDOWS-TODO(W1): `cmd /C` is the stand-in for `sh -c`; confirm it is the shell to use.
pub fn shell_command(command: &str) -> tokio::process::Command {
    let mut shell = tokio::process::Command::new("cmd");
    shell.arg("/C").arg(command);
    shell
}

/// WINDOWS-TODO(W1): a Job Object holding the command and everything it starts.
pub struct ProcessGroup(());

impl ProcessGroup {
    // WINDOWS-TODO(W1): TerminateJobObject. Until then only the direct child is
    // killed, by `kill_on_drop`.
    pub fn kill(&self) {}
}

pub fn spawn_group(
    command: &mut tokio::process::Command,
) -> io::Result<(tokio::process::Child, ProcessGroup)> {
    Ok((command.spawn()?, ProcessGroup(())))
}

// WINDOWS-TODO(W1): CREATE_NEW_PROCESS_GROUP | DETACHED_PROCESS creation flags.
pub fn spawn_detached(command: &mut tokio::process::Command) -> io::Result<tokio::process::Child> {
    command.spawn()
}

// WINDOWS-TODO(W1): Windows cannot replace a process; run the command, wait, and exit with its code.
pub fn exec(_command: &mut std::process::Command) -> io::Error {
    unsupported("replacing the process")
}

/// Real: Ctrl+C or Ctrl+Break.
// WINDOWS-TODO(W5): also stop on logoff and shutdown (tokio::signal::windows::ctrl_logoff/ctrl_shutdown)
// once the daemon runs as a logon task.
pub async fn shutdown_signal() {
    let Ok(mut ctrl_break) = tokio::signal::windows::ctrl_break() else {
        let _ = tokio::signal::ctrl_c().await;
        return;
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = ctrl_break.recv() => {}
    }
}
