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

// WINDOWS-TODO(W2): open the hooks pipe as a message-mode client.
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

// WINDOWS-TODO(W2): a message-mode pipe server with a 4 MiB in-buffer, one instance per sender.
pub fn bind_datagram(_path: &Path) -> io::Result<Datagram> {
    Err(unsupported())
}

impl Datagram {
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
