//! Unix domain sockets: datagram sockets for hooks and events, a stream socket
//! for commands. Each socket file is mode 0600 inside the 0700 runtime directory.

use std::{io, path::Path, time::Duration};

/// An unbound datagram socket that can send any record. macOS limits a
/// datagram to the sender's send buffer, 2 KiB by default.
pub struct RecordSender(std::os::unix::net::UnixDatagram);

pub fn record_sender() -> io::Result<RecordSender> {
    let socket = std::os::unix::net::UnixDatagram::unbound()?;
    rustix::net::sockopt::set_socket_send_buffer_size(&socket, crate::wire::MAX_RECORD + 1024)?;
    Ok(RecordSender(socket))
}

impl RecordSender {
    pub fn set_nonblocking(&self, nonblocking: bool) -> io::Result<()> {
        self.0.set_nonblocking(nonblocking)
    }

    /// Send one record once, with no retry.
    pub fn send(&self, bytes: &[u8], target: &Path) -> io::Result<()> {
        self.0.send_to(bytes, target).map(drop)
    }
}

/// Send one record, retrying for up to `patience` while the receiver's queue is
/// full. Linux blocks a full blocking send; macOS fails it with ENOBUFS.
pub fn send_record(
    sender: &RecordSender,
    bytes: &[u8],
    target: &Path,
    patience: Duration,
) -> io::Result<()> {
    let deadline = std::time::Instant::now() + patience;
    loop {
        let error = match sender.0.send_to(bytes, target) {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        let full = error.kind() == io::ErrorKind::WouldBlock
            || error.raw_os_error() == Some(rustix::io::Errno::NOBUFS.raw_os_error());
        if !full || std::time::Instant::now() >= deadline {
            return Err(error);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The receiving end of a datagram endpoint.
pub struct Datagram(tokio::net::UnixDatagram);

/// The sending end of [`datagram_pair`].
pub struct DatagramSender(tokio::net::UnixDatagram);

impl DatagramSender {
    /// Send one datagram to the paired receiver.
    pub async fn send(&self, bytes: &[u8]) -> io::Result<()> {
        self.0.send(bytes).await.map(drop)
    }
}

/// A connected, unnamed sender and receiver for tests, so they need no socket
/// file and no OS socket type. Needs a Tokio runtime.
pub fn datagram_pair() -> io::Result<(DatagramSender, Datagram)> {
    let (sender, receiver) = tokio::net::UnixDatagram::pair()?;
    Ok((DatagramSender(sender), Datagram(receiver)))
}

/// Bind a datagram endpoint, replacing a stale socket file, mode 0600.
pub fn bind_datagram(path: &Path) -> io::Result<Datagram> {
    use std::os::unix::fs::PermissionsExt;
    remove_stale(path)?;
    let socket = tokio::net::UnixDatagram::bind(path)?;
    // Best effort: the kernel may clamp it, and the default still works for hooks.
    let _ = rustix::net::sockopt::set_socket_recv_buffer_size(&socket, crate::wire::RECEIVE_BUFFER);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(Datagram(socket))
}

impl Datagram {
    pub async fn recv(&self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0.recv(bytes).await
    }

    /// Ask the kernel to attach each sender's credentials. Linux only; elsewhere
    /// the sender stays unknown and this succeeds without doing anything.
    #[cfg(all(feature = "attention", target_os = "linux"))]
    pub fn pass_credentials(&self) -> io::Result<()> {
        Ok(rustix::net::sockopt::set_socket_passcred(&self.0, true)?)
    }

    #[cfg(not(all(feature = "attention", target_os = "linux")))]
    pub fn pass_credentials(&self) -> io::Result<()> {
        Ok(())
    }

    /// One datagram and, where credentials are passed, the sender's pid.
    #[cfg(all(feature = "attention", target_os = "linux"))]
    pub async fn recv_with_sender(&self, bytes: &mut [u8]) -> io::Result<(usize, Option<i32>)> {
        use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
        use std::{io::IoSliceMut, mem::MaybeUninit};
        use tokio::io::Interest;
        let socket = &self.0;
        loop {
            socket.readable().await?;
            let got = socket.try_io(Interest::READABLE, || {
                let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmCredentials(1))];
                let mut ancillary = RecvAncillaryBuffer::new(&mut space);
                let mut iov = [IoSliceMut::new(&mut *bytes)];
                let received = recvmsg(socket, &mut iov, &mut ancillary, RecvFlags::empty())
                    .map_err(io::Error::from)?;
                let pid = ancillary.drain().find_map(|message| match message {
                    RecvAncillaryMessage::ScmCredentials(credentials) => {
                        Some(credentials.pid.as_raw_nonzero().get())
                    }
                    _ => None,
                });
                Ok((received.bytes, pid))
            });
            match got {
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                got => return got,
            }
        }
    }

    #[cfg(not(all(feature = "attention", target_os = "linux")))]
    pub async fn recv_with_sender(&self, bytes: &mut [u8]) -> io::Result<(usize, Option<i32>)> {
        Ok((self.0.recv(bytes).await?, None))
    }
}

/// The commands endpoint: a listening stream socket.
pub struct CommandListener(tokio::net::UnixListener);

/// Bind the commands endpoint, replacing a stale socket file, mode 0600.
pub fn bind_commands(path: &Path) -> io::Result<CommandListener> {
    use std::os::unix::fs::PermissionsExt;
    remove_stale(path)?;
    let listener = tokio::net::UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(CommandListener(listener))
}

impl CommandListener {
    pub async fn accept(&self) -> io::Result<CommandStream> {
        Ok(CommandStream(self.0.accept().await?.0))
    }
}

/// One commands connection, either end.
pub struct CommandStream(tokio::net::UnixStream);

pub type CommandReader = tokio::net::unix::OwnedReadHalf;
pub type CommandWriter = tokio::net::unix::OwnedWriteHalf;

impl CommandStream {
    pub fn into_split(self) -> (CommandReader, CommandWriter) {
        self.0.into_split()
    }
}

/// Connect to the commands endpoint as a client.
pub async fn command_client(path: &Path) -> io::Result<CommandStream> {
    Ok(CommandStream(tokio::net::UnixStream::connect(path).await?))
}

fn remove_stale(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// The live endpoint: a stream socket, mode 0600, that accepts only this user.
pub struct LiveListener(tokio::net::UnixListener);

pub type LiveReader = tokio::net::unix::OwnedReadHalf;
pub type LiveWriter = tokio::net::unix::OwnedWriteHalf;

/// Bind the live endpoint. A socket file a running daemon still answers on is
/// refused with `AddrInUse`; a dead one is replaced.
pub fn bind_live(path: &Path) -> io::Result<LiveListener> {
    use std::os::unix::fs::PermissionsExt;
    match std::os::unix::net::UnixStream::connect(path) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AddrInUse,
                format!("{} is served by a running daemon", path.display()),
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => remove_stale(path)?,
        Err(error) => return Err(error),
    }
    let listener = tokio::net::UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    Ok(LiveListener(listener))
}

impl LiveListener {
    pub async fn accept(&self) -> io::Result<(LiveReader, LiveWriter)> {
        loop {
            let (stream, _) = self.0.accept().await?;
            let uid = rustix::process::getuid().as_raw();
            if stream.peer_cred().is_ok_and(|peer| peer.uid() == uid) {
                return Ok(stream.into_split());
            }
        }
    }
}

pub async fn live_client(path: &Path) -> io::Result<(LiveReader, LiveWriter)> {
    Ok(tokio::net::UnixStream::connect(path).await?.into_split())
}
