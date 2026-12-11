//! Windows transport: a stub that compiles and refuses. Every call answers
//! `Unsupported`, so the daemon stops at bind and the hook gives up quietly.
//!
//! WINDOWS-TODO(W2): named pipes, `\\.\pipe\switchboard-<hash(runtime_dir)>-{hooks,events,commands}`.
//! Message-mode pipes for hooks and events keep one record per message, so the
//! framing and the wire format stay unchanged; a byte-mode pipe serves commands.
//! The pipe's default DACL limits it to the owner; senders still give up after
//! their patience. `config::*_socket()` keeps returning a `PathBuf`, which only
//! names the endpoint here.

use std::{io, path::Path, time::Duration};

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "switchboard IPC is not implemented on Windows yet",
    )
}

pub struct RecordSender(());

// WINDOWS-TODO(W2): `record_sender()` takes no endpoint, so it opens nothing: it returns a
// handle that opens the pipe lazily, on each `send(bytes, target)` / `send_record(..)`, as a
// message-mode client of the pipe `target` names.
pub fn record_sender() -> io::Result<RecordSender> {
    Err(unsupported())
}

impl RecordSender {
    pub fn set_nonblocking(&self, _nonblocking: bool) -> io::Result<()> {
        Err(unsupported())
    }

    pub fn send(&self, _bytes: &[u8], _target: &Path) -> io::Result<()> {
        Err(unsupported())
    }
}

// WINDOWS-TODO(W2): one message per record, retried while the pipe is busy until `patience`.
pub fn send_record(
    _sender: &RecordSender,
    _bytes: &[u8],
    _target: &Path,
    _patience: Duration,
) -> io::Result<()> {
    Err(unsupported())
}

pub struct Datagram(());

/// The sending end of [`datagram_pair`].
pub struct DatagramSender(());

impl DatagramSender {
    pub async fn send(&self, _bytes: &[u8]) -> io::Result<()> {
        Err(unsupported())
    }
}

// WINDOWS-TODO(W2): a connected sender and receiver that need no pipe name (an in-memory
// channel, or an anonymous message-mode pipe pair).
pub fn datagram_pair() -> io::Result<(DatagramSender, Datagram)> {
    Err(unsupported())
}

// WINDOWS-TODO(W2): a message-mode pipe server with a 4 MiB in-buffer, one instance per sender.
pub fn bind_datagram(_path: &Path) -> io::Result<Datagram> {
    Err(unsupported())
}

impl Datagram {
    // WINDOWS-TODO(W2): a message-mode ReadFile into a too-small buffer fails with
    // ERROR_MORE_DATA. `recv` must surface that as a length greater than
    // `wire::MAX_RECORD` (the collector reads into a `MAX_RECORD + 1` buffer), not as an
    // error, so the collector's oversize detection keeps working as on Unix.
    pub async fn recv(&self, _bytes: &mut [u8]) -> io::Result<usize> {
        Err(unsupported())
    }

    // WINDOWS-TODO(W2): GetNamedPipeClientProcessId gives the sender's pid.
    pub fn pass_credentials(&self) -> io::Result<()> {
        Err(unsupported())
    }

    pub async fn recv_with_sender(&self, _bytes: &mut [u8]) -> io::Result<(usize, Option<i32>)> {
        Err(unsupported())
    }
}

pub struct CommandListener(());

// WINDOWS-TODO(W2): a byte-mode pipe server, a fresh instance per accepted client.
pub fn bind_commands(_path: &Path) -> io::Result<CommandListener> {
    Err(unsupported())
}

impl CommandListener {
    pub async fn accept(&self) -> io::Result<CommandStream> {
        Err(unsupported())
    }
}

pub struct CommandStream(());

pub type CommandReader = tokio::io::Empty;
pub type CommandWriter = tokio::io::Sink;

impl CommandStream {
    pub fn into_split(self) -> (CommandReader, CommandWriter) {
        (tokio::io::empty(), tokio::io::sink())
    }
}

// WINDOWS-TODO(W2): connect to the commands pipe, waiting while every instance is busy.
pub async fn command_client(_path: &Path) -> io::Result<CommandStream> {
    Err(unsupported())
}

pub struct LiveListener(());

pub type LiveReader = tokio::io::Empty;
pub type LiveWriter = tokio::io::Sink;

// WINDOWS-TODO(W2): a byte-mode pipe server for the live feed, refusing to bind while another
// daemon serves it, and accepting only this user.
pub fn bind_live(_path: &Path) -> io::Result<LiveListener> {
    Err(unsupported())
}

impl LiveListener {
    pub async fn accept(&self) -> io::Result<(LiveReader, LiveWriter)> {
        Err(unsupported())
    }
}

// WINDOWS-TODO(W2): connect to the live pipe.
pub async fn live_client(_path: &Path) -> io::Result<(LiveReader, LiveWriter)> {
    Err(unsupported())
}
