//! `switchboard bar --follow`: one line per change to `live.json`.

use crate::{
    bar::Bar,
    present::{
        self, Feed,
        subscribe::{Change, Subscription},
        watch,
    },
    process,
};
use std::{io, os::unix::fs::DirBuilderExt, path::Path};

pub async fn run(
    path: &Path,
    bar: Bar,
    read: impl Fn(&Path) -> io::Result<Feed>,
    mut emit: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    let mut changes = Subscription::new(path);
    let mut change = changes.next().await?;
    let mut publisher = None;
    let mut shown = None;
    loop {
        let feed = match change {
            Change::Line(line) => present::parse(&line),
            Change::File => read(path),
        };
        match feed {
            // Half-written; the next change brings the rest.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {}
            feed => {
                let feed = feed.unwrap_or_default();
                publisher = present::live_owner(&feed).and_then(process::open_watch);
                let next = bar.show(&feed, publisher.is_some());
                if shown.as_ref() != Some(&next) {
                    emit(&next)?;
                    shown = Some(next);
                }
            }
        }
        change = tokio::select! {
            change = changes.next() => change?,
            _ = watch::exited(publisher.as_ref()) => Change::File,
        };
    }
}
