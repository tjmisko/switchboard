//! The transport for the daemon's three endpoints. Every other module speaks to
//! these neutral types, so no caller names a socket type or carries a `#[cfg]`.
//!
//! - `hooks.sock`: datagrams carrying one binary wire record each, at most
//!   [`crate::wire::MAX_RECORD`] bytes. Senders never block the harness: they
//!   give up after a short patience.
//! - `events.sock`: datagrams carrying JSON reports. The receiver can learn the
//!   sender's pid where the OS says it (`SCM_CREDENTIALS` on Linux).
//! - `commands.sock`: a stream; one line in, one reply out, then close.
//!
//! Each endpoint is named by the path `config::*_socket()` returns. On Unix that
//! path is the socket itself; on Windows it only names the pipe (see
//! `docs/windows-port.md`).

#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

#[cfg(unix)]
use unix as os;
#[cfg(windows)]
use windows as os;

pub use os::{
    CommandListener, CommandReader, CommandStream, CommandWriter, Datagram, DatagramSender,
    LiveListener, LiveReader, LiveWriter, RecordSender, bind_commands, bind_datagram, bind_live,
    command_client, datagram_pair, live_client, record_sender, send_record,
};
