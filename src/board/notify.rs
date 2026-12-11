use rustix::fs::inotify;
use std::{
    io,
    mem::MaybeUninit,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    path::Path,
};

// Wakes the bar's poll loop when a file in a watched directory is replaced.
pub struct FeedNotify {
    fd: OwnedFd,
}

impl FeedNotify {
    pub fn new(files: &[&Path]) -> io::Result<FeedNotify> {
        let fd = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)?;
        let mut watched = 0;
        for dir in files.iter().filter_map(|file| file.parent()) {
            if !dir.is_dir() {
                continue;
            }
            inotify::add_watch(
                &fd,
                dir,
                inotify::WatchFlags::MOVED_TO
                    | inotify::WatchFlags::CLOSE_WRITE
                    | inotify::WatchFlags::CREATE
                    | inotify::WatchFlags::DELETE,
            )?;
            watched += 1;
        }
        if watched == 0 {
            return Err(io::Error::other("no directory to watch"));
        }
        Ok(FeedNotify { fd })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    pub fn drain(&self) -> io::Result<()> {
        let mut buf = [MaybeUninit::uninit(); 4096];
        let mut events = inotify::Reader::new(&self.fd, &mut buf);
        loop {
            match events.next() {
                Ok(_) => {}
                Err(rustix::io::Errno::AGAIN) => return Ok(()),
                Err(error) => return Err(error.into()),
            }
        }
    }
}

// Without a watch the bar still refreshes on its timer.
pub fn feed_notify() -> Option<FeedNotify> {
    let feed = crate::config::feed_path();
    let names = crate::names::path();
    FeedNotify::new(&[&feed, &names])
        .inspect_err(|error| eprintln!("switchboard ui: no file watch, polling: {error}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::event::{PollFd, PollFlags, Timespec, poll};

    fn ready(notify: &FeedNotify) -> bool {
        let mut fds = [PollFd::from_borrowed_fd(notify.fd(), PollFlags::IN)];
        let wait = Timespec {
            tv_sec: 0,
            tv_nsec: 200_000_000,
        };
        poll(&mut fds, Some(&wait)).unwrap() > 0
    }

    #[test]
    fn should_wake_when_the_feed_is_replaced() {
        let dir = super::super::scratch_helper::scratch(format!(
            "switchboard-notify-{}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let feed = dir.join("live.json");
        let notify = FeedNotify::new(&[&feed]).unwrap();
        assert!(!ready(&notify));
        std::fs::write(dir.join("live.tmp"), "{}").unwrap();
        std::fs::rename(dir.join("live.tmp"), &feed).unwrap();
        assert!(ready(&notify));
        notify.drain().unwrap();
        assert!(!ready(&notify));
    }

    #[test]
    fn should_refuse_when_no_directory_exists() {
        assert!(FeedNotify::new(&[Path::new("/nonexistent/switchboard/live.json")]).is_err());
    }
}
