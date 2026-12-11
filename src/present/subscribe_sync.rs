//! The live socket for poll loops without tokio.

use std::{
    io::{self, Read},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    path::Path,
};

pub struct SyncSubscription {
    stream: UnixStream,
    buffer: Vec<u8>,
}

impl SyncSubscription {
    pub fn connect(socket: &Path) -> io::Result<SyncSubscription> {
        let stream = UnixStream::connect(socket)?;
        stream.set_nonblocking(true)?;
        Ok(SyncSubscription {
            stream,
            buffer: Vec::new(),
        })
    }

    // Reads what is ready and returns the newest whole line. `UnexpectedEof` means the daemon left.
    pub fn latest(&mut self) -> io::Result<Option<String>> {
        let mut chunk = [0; 64 * 1024];
        let closed = loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => break true,
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break false,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        };
        let latest = take_latest(&mut self.buffer);
        if closed && latest.is_none() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        latest
            .map(|line| {
                String::from_utf8(line)
                    .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
            })
            .transpose()
    }
}

impl AsFd for SyncSubscription {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

fn take_latest(buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    let end = buffer.iter().rposition(|b| *b == b'\n')?;
    let start = buffer[..end]
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |i| i + 1);
    let line = buffer[start..end].to_vec();
    buffer.drain(..=end);
    Some(line)
}

#[cfg(test)]
mod tests {
    use super::take_latest;

    #[test]
    fn should_return_the_newest_whole_line_when_several_arrived() {
        let mut buffer = b"one\ntwo\nthr".to_vec();
        assert_eq!(take_latest(&mut buffer), Some(b"two".to_vec()));
        assert_eq!(buffer, b"thr");
    }

    #[test]
    fn should_keep_a_partial_line_when_no_newline_arrived() {
        let mut buffer = b"partial".to_vec();
        assert_eq!(take_latest(&mut buffer), None);
        assert_eq!(buffer, b"partial");
        buffer.extend_from_slice(b" rest\n");
        assert_eq!(take_latest(&mut buffer), Some(b"partial rest".to_vec()));
        assert!(buffer.is_empty());
    }
}
