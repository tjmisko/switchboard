//! `switchboard bar --follow`: one line per change to `live.json`.

use crate::{
    bar::format::summary,
    present::{self, Feed, watch::FeedWatch},
    process,
};
use std::{io, os::unix::fs::DirBuilderExt, path::Path};

fn line(feed: &Feed, up: bool) -> String {
    let mut line: serde_json::Value = serde_json::from_str(&summary::bar(feed)).unwrap_or_default();
    line["up"] = up.into();
    line.to_string()
}

pub async fn run(
    path: &Path,
    read: impl Fn(&Path) -> io::Result<Feed>,
    mut emit: impl FnMut(&str) -> io::Result<()>,
) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let mut changes = FeedWatch::new(path)?;
    let mut publisher = None;
    let mut shown = None;
    loop {
        match read(path) {
            // Half-written; the next change brings the rest.
            Err(error) if error.kind() == io::ErrorKind::InvalidData => {}
            feed => {
                let feed = feed.unwrap_or_default();
                publisher = present::live_owner(&feed).and_then(process::open_watch);
                let next = match publisher {
                    Some(_) => line(&feed, true),
                    None => line(&Feed::default(), false),
                };
                if shown.as_ref() != Some(&next) {
                    emit(&next)?;
                    shown = Some(next);
                }
            }
        }
        let exited = async {
            match &publisher {
                Some(watch) => {
                    let _ = watch.readable().await;
                }
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            changed = changes.changed() => changed?,
            _ = exited => {}
        }
    }
}
