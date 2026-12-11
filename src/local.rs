//! Local stream transport: a Unix socket in the runtime directory.

use std::{io, os::unix::fs::PermissionsExt, path::Path, path::PathBuf};
use tokio::net::{
    UnixListener, UnixStream,
    unix::{OwnedReadHalf, OwnedWriteHalf},
};

pub type Reader = OwnedReadHalf;
pub type Writer = OwnedWriteHalf;

pub fn socket_for(feed: &Path) -> PathBuf {
    feed.with_file_name("live.sock")
}

pub struct LocalListener(UnixListener);

impl LocalListener {
    pub fn bind(path: &Path) -> io::Result<LocalListener> {
        match std::os::unix::net::UnixStream::connect(path) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    format!("{} is served by a running daemon", path.display()),
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                match std::fs::remove_file(path) {
                    Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                    _ => {}
                }
            }
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        Ok(LocalListener(listener))
    }

    pub async fn accept(&self) -> io::Result<(Reader, Writer)> {
        loop {
            let (stream, _) = self.0.accept().await?;
            let uid = rustix::process::getuid().as_raw();
            if stream.peer_cred().is_ok_and(|peer| peer.uid() == uid) {
                return Ok(stream.into_split());
            }
        }
    }
}

pub async fn connect(path: &Path) -> io::Result<(Reader, Writer)> {
    Ok(UnixStream::connect(path).await?.into_split())
}
