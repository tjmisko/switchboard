//! Waits for `live.json` to change.

use std::{io, path::Path};

pub async fn exited(publisher: Option<&crate::sys::ExitWatch>) {
    match publisher {
        Some(publisher) => drop(publisher.exited().await),
        None => std::future::pending().await,
    }
}

#[cfg(target_os = "linux")]
pub struct FeedWatch(crate::sys::linux::DirWatch);

#[cfg(target_os = "linux")]
impl FeedWatch {
    pub fn new(path: &Path) -> io::Result<FeedWatch> {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::other("feed path has no directory"));
        };
        crate::sys::linux::watch_dirs(&[dir], vec![name.as_encoded_bytes().to_vec()]).map(FeedWatch)
    }

    pub async fn changed(&mut self) -> io::Result<()> {
        while !self.0.changed().await? {}
        Ok(())
    }
}

// No file watch outside Linux yet: compare the file's stamp four times a second.
#[cfg(not(target_os = "linux"))]
pub struct FeedWatch {
    path: std::path::PathBuf,
    stamp: Option<crate::sys::FileStamp>,
}

#[cfg(not(target_os = "linux"))]
impl FeedWatch {
    fn stamp(path: &Path) -> Option<crate::sys::FileStamp> {
        crate::sys::file_stamp(path)
    }

    pub fn new(path: &Path) -> io::Result<FeedWatch> {
        Ok(FeedWatch {
            path: path.to_owned(),
            stamp: Self::stamp(path),
        })
    }

    pub async fn changed(&mut self) -> io::Result<()> {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            let stamp = Self::stamp(&self.path);
            if stamp != self.stamp {
                self.stamp = stamp;
                return Ok(());
            }
        }
    }
}
