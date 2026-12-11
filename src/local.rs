//! Local stream transport: a Unix socket in the runtime directory.

use std::{io, path::Path, path::PathBuf};

pub type Reader = crate::ipc::LiveReader;
pub type Writer = crate::ipc::LiveWriter;

pub fn socket_for(feed: &Path) -> PathBuf {
    feed.with_file_name("live.sock")
}

pub struct LocalListener(crate::ipc::LiveListener);

impl LocalListener {
    pub fn bind(path: &Path) -> io::Result<LocalListener> {
        Ok(LocalListener(crate::ipc::bind_live(path)?))
    }

    pub async fn accept(&self) -> io::Result<(Reader, Writer)> {
        self.0.accept().await
    }
}

pub async fn connect(path: &Path) -> io::Result<(Reader, Writer)> {
    crate::ipc::live_client(path).await
}
