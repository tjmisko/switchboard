use rustix::event::kqueue::{self, Event, EventFilter, EventFlags, VnodeEvents};
use rustix::fs::{Mode, OFlags};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::Path;
use std::time::Duration;
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;

pub struct DirWatch {
    queue: AsyncFd<OwnedFd>,
    _dir: OwnedFd,
}

pub fn watch_dir(dir: &Path) -> io::Result<DirWatch> {
    let dir = rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let queue = kqueue::kqueue()?;
    let change = Event::new(
        EventFilter::Vnode {
            vnode: dir.as_raw_fd(),
            flags: VnodeEvents::WRITE | VnodeEvents::DELETE | VnodeEvents::RENAME,
        },
        EventFlags::ADD | EventFlags::CLEAR,
        std::ptr::null_mut(),
    );
    let mut none: [Event; 0] = [];
    // SAFETY: the watched fd is held in `DirWatch` beside the kqueue.
    unsafe { kqueue::kevent(&queue, &[change], &mut none, Some(Duration::ZERO)) }?;
    Ok(DirWatch {
        queue: AsyncFd::with_interest(queue, Interest::READABLE)?,
        _dir: dir,
    })
}

impl DirWatch {
    pub async fn changed(&self) -> io::Result<()> {
        loop {
            let mut guard = self.queue.readable().await?;
            let count = self.drain()?;
            guard.clear_ready();
            if count > 0 {
                return Ok(());
            }
        }
    }

    fn drain(&self) -> io::Result<usize> {
        let mut events = Vec::with_capacity(8);
        // SAFETY: the change list is empty, so no fd is registered here.
        let count = unsafe {
            kqueue::kevent(
                self.queue.get_ref(),
                &[],
                rustix::buffer::spare_capacity(&mut events),
                Some(Duration::ZERO),
            )
        }?;
        Ok(count)
    }
}
