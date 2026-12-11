//! Follows the daemon's live socket, or `live.json` when the socket is absent.

use super::watch::FeedWatch;
use crate::local;
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{io::AsyncBufReadExt, time::Instant};

const RETRY_FIRST: Duration = Duration::from_millis(100);
const RETRY_MAX: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    Line(String),
    File,
}

enum Source {
    Start,
    Socket(tokio::io::BufReader<local::Reader>),
    File { watch: FeedWatch, retry: Instant },
}

pub struct Subscription {
    feed: PathBuf,
    socket: PathBuf,
    source: Source,
    line: Vec<u8>,
    backoff: Duration,
}

impl Subscription {
    pub fn new(feed: &Path) -> Subscription {
        Subscription::with_socket(feed, &local::socket_for(feed))
    }

    pub fn with_socket(feed: &Path, socket: &Path) -> Subscription {
        Subscription {
            feed: feed.to_owned(),
            socket: socket.to_owned(),
            source: Source::Start,
            line: Vec::new(),
            backoff: RETRY_FIRST,
        }
    }

    pub fn on_socket(&self) -> bool {
        matches!(self.source, Source::Socket(_))
    }

    // `File` means read live.json now. Cancel safe.
    pub async fn next(&mut self) -> io::Result<Change> {
        loop {
            match &mut self.source {
                Source::Start => {
                    if !self.connect().await {
                        self.fall_back()?;
                        return Ok(Change::File);
                    }
                }
                Source::Socket(reader) => {
                    let read = reader.read_until(b'\n', &mut self.line).await;
                    if matches!(read, Ok(n) if n > 0) && self.line.ends_with(b"\n") {
                        self.line.pop();
                        let line = String::from_utf8(std::mem::take(&mut self.line))
                            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error));
                        return line.map(Change::Line);
                    }
                    self.line.clear();
                    self.fall_back()?;
                    return Ok(Change::File);
                }
                Source::File { watch, retry } => {
                    let changed = tokio::select! {
                        changed = watch.changed() => { changed?; true }
                        _ = tokio::time::sleep_until(*retry) => false,
                    };
                    if self.connect().await {
                        continue;
                    }
                    if changed {
                        return Ok(Change::File);
                    }
                    self.backoff = (self.backoff * 2).min(RETRY_MAX);
                    if let Source::File { retry, .. } = &mut self.source {
                        *retry = Instant::now() + self.backoff;
                    }
                }
            }
        }
    }

    async fn connect(&mut self) -> bool {
        let Ok((reader, _)) = local::connect(&self.socket).await else {
            return false;
        };
        self.source = Source::Socket(tokio::io::BufReader::new(reader));
        self.backoff = RETRY_FIRST;
        true
    }

    fn fall_back(&mut self) -> io::Result<()> {
        self.source = Source::File {
            watch: FeedWatch::new(&self.feed)?,
            retry: Instant::now() + self.backoff,
        };
        Ok(())
    }
}
