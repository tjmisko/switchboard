# Windows port

Status: the crate compiles for Windows (`scripts/check-windows`), and every
Windows-specific answer is a stub. Linux and macOS behave as before. The
units below replace the stubs one file each.

This note is the map: which neutral API each OS answers, which unit fills
each stub, and the decisions that need the repository owner's review.

## Rule

Unix-specific APIs (`std::os::unix`, `rustix`, `tokio::net::Unix*`,
`tokio::signal::unix`, `/proc` paths) appear only in:

- `src/sys/` (the OS boundary),
- `src/ipc/` (the transport for the daemon's endpoints),
- backend code that is gated to its OS: the modules `wm/x11.rs`, `mux/herdr.rs`,
  `terminal/pty_owner.rs`, `window_context.rs`, `wm/kwin.rs` and the bar's
  `board/{notify,wayland,x11}.rs` (Linux only), `present/subscribe_sync.rs`
  (Unix only), and the `#[cfg(unix)]` socket calls inside `wm/hyprland.rs`,
  `wm/i3.rs`, `wm/niri.rs`, `terminal/herdr_app.rs` and Codex's control socket
  in `codex.rs` (their parsers compile everywhere).

`mux/tmux.rs` and `terminal/kitty.rs` compile on every OS and no longer contain
Unix APIs.

Known leak (W1): `codex/recovery.rs` reads `/proc/net/tcp*` and
`/proc/<pid>/fd` directly. It compiles on Windows and finds nothing there.
Replace it with a `sys` call when Codex recovery is ported.

Everything else calls neutral APIs and carries no `#[cfg]` for a process,
file or socket fact.

## Seam map

| Seam | Neutral API | Unix | Windows | Unit |
|---|---|---|---|---|
| Hooks endpoint | `ipc::record_sender() -> RecordSender`, `RecordSender::{set_nonblocking, send}`, `ipc::send_record(&RecordSender, &[u8], &Path, Duration)` | `ipc/unix.rs`: unbound datagram socket, SO_SNDBUF 65 KiB, ENOBUFS/EAGAIN retry until the patience | stub | W2 |
| Hooks and events receivers | `ipc::bind_datagram(&Path) -> Datagram`, `Datagram::{recv, recv_with_sender, pass_credentials}`; for tests `ipc::datagram_pair() -> (DatagramSender, Datagram)` | datagram socket, mode 0600, 4 MiB SO_RCVBUF; `SCM_CREDENTIALS` on Linux with `attention` | stub | W2 |
| Live endpoint | `ipc::bind_live(&Path) -> LiveListener`, `LiveListener::accept() -> (LiveReader, LiveWriter)`, `ipc::live_client(&Path)`; `local` wraps them | stream socket, mode 0600, same uid only; a live daemon's socket is refused | stub | W2 |
| Commands endpoint | `ipc::bind_commands(&Path) -> CommandListener`, `CommandListener::accept() -> CommandStream`, `CommandStream::into_split() -> (CommandReader, CommandWriter)`, `ipc::command_client(&Path) -> CommandStream` | stream socket, mode 0600 | stub | W2 |
| Processes | `sys::{processes, stat, cmdline, cwd, environ, uid, started_ms, listening, hostname, boot_id}` | `sys/linux.rs`, `sys/macos/` | stub (empty, `None`); `hostname` real; `boot_id` zero (see below) | W1 |
| Exits | `sys::watch_exit(pid, starttime) -> Option<ExitWatch>`, `ExitWatch::exited().await` | pidfd (Linux), kqueue (macOS) | stub (`None`); `exited()` never resolves | W1 |
| Users | `sys::{same_user, own_uid, parent_pid}` | `sys/unix.rs`: uid comparison, getppid | stub (`None`, 0) | W1 |
| Private files | `sys::{private_dir, private_dirs_create, private_file}` | 0700 directories, 0600 files | creates, but refuses any path not under `%LOCALAPPDATA%` or `%USERPROFILE%`; no ACL is set | W1 (owner-only DACL) |
| File stamps | `sys::file_stamp(&Path) -> Option<FileStamp>` (identity, modified, len) | inode, mtime, length | modified and length; identity 0 | W1 |
| Files, other | `sys::{open_nonblocking, open_own_tty, is_executable, is_socket, tty_number}` | O_NONBLOCK, O_NOCTTY + owner check, mode bits, socket type, `st_rdev` | real: plain open; no tty; executable by extension; no sockets | W1 |
| Commands | `sys::shell_command(&str)`, `sys::spawn_group(&mut Command) -> (Child, ProcessGroup)`, `ProcessGroup::kill()`, `sys::spawn_detached`, `sys::exec` | `sh -c`, process group + SIGKILL to the group, `exec` | `cmd /C`; no group (only `kill_on_drop` of the child); `exec` Unsupported | W1 |
| Signals | `sys::shutdown_signal().await` | SIGINT or SIGTERM | real: Ctrl+C or Ctrl+Break | W5 (service stop) |
| Paths and secrets | `sys::{home_dir, runtime_base, random_bytes, path_bytes, path_from_bytes}` | `HOME`, none, `/dev/urandom`, exact bytes | real: `USERPROFILE`, `%LOCALAPPDATA%`, encoded bytes / lossy UTF-8; `random_bytes` stub | W1 |
| Desktop | `wm::Wm` (`detect`, `name`, `focus_strategy`, `windows`, `active_address`, `focus`), `wm::watch_layout`, `wm::Desktop` | Hyprland, i3, X11; Accessibility | `Wm::Win32` stub: `detect()` is `None` and `available()` false, so setup and navigation report no desktop; the queries answer Unsupported | W3 |
| Focus strategy | `nav::focus::FocusStrategy::ExactWindow` | Hyprland | Windows: one HWND, confirmed by the foreground event | W3 |
| Hotkeys | `keys` (`switchboard keys` on macOS) | macOS only | none | W3 |
| Panes | `terminal::wezterm` (`default_socket_dir`, `[sbw:GUI:WINDOW]` marker) | XDG_RUNTIME_DIR / `~/.local/share/wezterm` | `~/.local/share/wezterm` as on macOS; pane to window by the title marker | W4 |
| Install and autostart | `install.sh`, `scripts/install*` | systemd user unit, launchd | none | W5 |
| CI and smoke | `scripts/check-windows`, `.github/workflows/ci.yml`, `scripts/smoke.py` | check-linux, check-macos | check-windows only; no Windows runner | W6 |

The endpoints keep their names: `config::{hooks,events,commands}_socket()`
still return a `PathBuf` in the runtime directory. On Windows that path only
names the endpoint; W2 derives the pipe from it.

## Stub inventory

Every stub carries a `// WINDOWS-TODO(W<n>):` comment. `rg 'WINDOWS-TODO\(W'`
lists them.

| Unit | Where | Count |
|---|---|---|
| W1 | `src/sys/windows.rs` (24), `tests/sys.rs` (1) | 25 |
| W2 | `src/ipc/windows.rs` (11), tests that need `ipc::datagram_pair` (8, `ignore`d on Windows) | 19 |
| W3 | `src/wm/win32.rs` (8), `src/keys.rs` (1) | 9 |
| W4 | `src/terminal/wezterm.rs` | 2 |
| W5 | `src/sys/windows.rs` (`shutdown_signal`); the installer has no file yet | 1 |
| W6 | `src/codex.rs` | 2 |

What each unit does:

- **W1, `sys/windows.rs`.** The process table (a Toolhelp32 snapshot),
  `starttime` as the creation time, `cwd`/`cmdline`/`environ` from the PEB,
  `same_user` by token SID, exits by waiting on a process handle, Job Objects
  for `spawn_group`, `CREATE_NEW_PROCESS_GROUP` for `spawn_detached`, a
  run-and-exit `exec`, the boot identity, `BCryptGenRandom` for
  `random_bytes`, the file index for `file_stamp`, owner-only DACLs for the
  private files (then the `%LOCALAPPDATA%`/`%USERPROFILE%` restriction below can
  go), and `Stat::tty` as below.
- **W2, `ipc/windows.rs`.** Named pipes
  `\\.\pipe\switchboard-<hash(runtime_dir)>-{hooks,events,commands}`.
  Message-mode pipes for hooks and events, so one write stays one record and
  the wire format is unchanged; a byte-mode pipe for commands. `record_sender()`
  takes no endpoint, so the sender opens the pipe lazily in
  `send(bytes, target)`. A message-mode `ReadFile` into a too-small buffer fails
  with `ERROR_MORE_DATA`; `recv` must report that as a length greater than
  `MAX_RECORD`, so the collector's oversize detection keeps working. Also
  `datagram_pair` for the tests.
  `GetNamedPipeClientProcessId` gives `recv_with_sender` its pid. Senders give
  up after the same patience (50 ms for hooks).
- **W3, `wm/win32.rs` and hotkeys.** `EnumWindows`, `GetForegroundWindow`,
  `SetForegroundWindow`, and a `SetWinEventHook` thread for `watch_layout`.
  Addresses are the HWND in hex (`0x...`). Global hotkeys through
  `RegisterHotKey`.
- **W4, WezTerm pane mapping.** Join WezTerm windows to their HWNDs by the
  `[sbw:GUI:WINDOW]` title marker, and panes to agents by the pane's root
  process.
- **W5, install and service.** An installer and a per-user logon task; stop
  on logoff as well as Ctrl+C.
- **W6, CI and smoke.** A Windows runner for `cargo test`, `scripts/smoke.py`
  on Windows, and the Codex app-server on Windows.

## What is not built for Windows

- The `attention` and `bar` features are Linux and macOS features. Windows
  needs neither; `scripts/check-windows` checks the default features only.
- Tests that need Unix (sockets, a pty, `sh`, tmux, `/proc`, signals) are
  compiled only on Unix: some files carry `#![cfg(unix)]`, single tests
  `#[cfg(unix)]`. `tests/common/unix.rs` holds the Unix-only helpers. Porting
  them belongs to W6. Portable tests are not hidden: one that a stub makes fail
  is `#[cfg_attr(windows, ignore = "WINDOWS-TODO(...)")]`, so it shows as ignored.
  The collector tests run on `ipc::datagram_pair`; the remaining tests that
  bind raw Unix sockets (`activity`, `hook`, `datagram`, `history_off_daemon`,
  `readers`, `report_daemon`, `live_socket`, the fake Hyprland/i3/herdr compositors,
  `window_context_start`, `codex_recovery`, `tmux`) still use Unix types and stay
  Unix-only.

## Decisions for review

Proposed defaults by the port owner, pending the repository owner's review:

1. **IPC is named pipes.** Message-mode pipes replace the datagram sockets
   for hooks and events; a byte-mode pipe serves commands.
2. **Window focus is a real Win32 backend**, not a no-op.
3. **Pane identity on Windows.** ConPTY has no tty, so `Stat::tty` carries the
   pid of the pane's root process: the ancestor whose parent is the terminal
   GUI. Unverified against WezTerm's Windows Lua API.
4. **Process groups are Job Objects.**
5. **Autostart is a per-user logon task** in the interactive session, not a
   service: focus and hotkeys need the user's desktop.
6. **Private files are refused outside the user's profile.** No ACL is set
   yet (W1), so `sys::{private_dir, private_dirs_create, private_file}` accept
   only a path under `%LOCALAPPDATA%` or `%USERPROFILE%`, whose inherited ACLs
   admit this user, SYSTEM and administrators, and fail with `PermissionDenied`
   otherwise. `config::runtime_dir` honours `SWITCHBOARD_RUNTIME_DIR`,
   `XDG_RUNTIME_DIR` and `XDG_STATE_HOME`, so on Windows pointing one at a shared
   directory makes the daemon refuse to start rather than put the focus token
   or summaries there. The check is lexical (case-insensitive, no `..`); it does
   not resolve junctions or symlinks. W1 replaces it with an owner-only DACL.

Decisions made in P0:

7. **The runtime directory is `%LOCALAPPDATA%\switchboard`.** `runtime_base()`
   returns `%LOCALAPPDATA%`, and `config::runtime_dir()` appends `switchboard`,
   the same way macOS lands in `~/Library/Caches/switchboard`.
8. **Home is `%USERPROFILE%`**, so the state, config and harness paths keep
   their Unix layout under it (`~/.local/state/switchboard`, `~/.config`,
   `~/.claude`, `~/.codex`).
9. **`shell_command` runs `cmd /C`** for the summary command. Confirm, or pick
   PowerShell.
10. **Codex on Windows uses the stdio proxy** (`codex app-server proxy`, or
    `SWITCHBOARD_CODEX`) whenever a Codex session is live, since there is no
    control socket. Recovery still needs the control endpoint (W6).
11. **Paths on the wire.** Unix keeps the exact bytes, so the journal is
    unchanged. Windows writes the encoded bytes (UTF-8 for any valid path) and
    decodes lossily; a journal does not move between OSes.
12. **The boot identity is zero** on Windows until W1, so process keys are
    still well-formed. Constraint for W1: ingest's `key.boot != boot_id()`
    check no longer tells reboots apart with a constant, so on Windows
    `Stat::starttime` must be the absolute process creation time (FILETIME),
    which differs across boots, or the real boot id must land in the same
    change. Neither may land alone.
13. **`FocusStrategy::ExactWindow` is shared** by Hyprland and Windows rather
    than a new variant: both focus one window and confirm by the active-window
    event.
14. **The commands client splits its stream** into a reader and a writer, as
    the server already did, so both ends use the same `ipc` types; the bytes
    on the wire are the same.
15. **`switchboard activity` sends through `ipc::record_sender`**, so its
    socket now also gets the larger send buffer the hook uses. The record is
    small; nothing else changes.
16. **`announce::write_to` takes `&Path`** instead of `&PathBuf`; callers with
    a `PathBuf` are unchanged.

## Checking from Linux

```sh
rustup target add x86_64-pc-windows-gnu
scripts/check-windows
```

`scripts/release-check` runs it when the target is installed and skips it with
a warning otherwise.

The script stubs the C compiler, as `check-macos` does, so the bundled
SQLite build script passes without MinGW. The MSVC target does not work
from Linux for the same build script.
