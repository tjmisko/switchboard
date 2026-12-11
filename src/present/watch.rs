//! Waits for `live.json` to change.

use std::{io, path::Path};

pub async fn exited(publisher: Option<&crate::sys::ExitWatch>) {
    match publisher {
        Some(publisher) => drop(publisher.readable().await),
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

// No inotify outside Linux: kqueue on macOS, else compare the file's stamp four times a second.
#[cfg(not(target_os = "linux"))]
pub struct FeedWatch {
    path: std::path::PathBuf,
    stamp: Option<(std::time::SystemTime, u64, u64)>,
    #[cfg(target_os = "macos")]
    dir: Option<crate::sys::macos::DirWatch>,
}

#[cfg(not(target_os = "linux"))]
impl FeedWatch {
    fn stamp(path: &Path) -> Option<(std::time::SystemTime, u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some((meta.modified().ok()?, meta.len(), meta.ino()))
    }

    pub fn new(path: &Path) -> io::Result<FeedWatch> {
        #[cfg(target_os = "macos")]
        let dir = path
            .parent()
            .and_then(|dir| crate::sys::macos::watch_dir(dir).ok());
        Ok(FeedWatch {
            path: path.to_owned(),
            stamp: Self::stamp(path),
            #[cfg(target_os = "macos")]
            dir,
        })
    }

    async fn wake(&self) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        if let Some(dir) = &self.dir {
            return dir.changed().await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        Ok(())
    }

    pub async fn changed(&mut self) -> io::Result<()> {
        loop {
            self.wake().await?;
            let stamp = Self::stamp(&self.path);
            if stamp != self.stamp {
                self.stamp = stamp;
                return Ok(());
            }
        }
    }
}
