use crate::{
    model::events::{Event, EventKind},
    history::{self, Edge, EdgeLog},
    journal, process,
    model::switchboard::Switchboard,
    wire,
};
use rusqlite::Connection;
use std::{
    fs::File,
    io::{self, BufReader, Read},
    path::{Path, PathBuf},
};

const CHUNK: usize = 20_000;

pub fn segments(dir: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|s| s == "sblog"))
        .collect();
    paths.sort();
    Ok(paths)
}

pub struct Frames {
    file: BufReader<File>,
}

impl Frames {
    pub fn open(path: &Path) -> io::Result<Self> {
        Ok(Self {
            file: BufReader::with_capacity(1 << 20, File::open(path)?),
        })
    }

    pub fn next_frame(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut prefix = [0; 4];
        if !fill(&mut self.file, &mut prefix)? {
            return Ok(None);
        }
        let len = u32::from_le_bytes(prefix) as usize;
        if !(10..=wire::MAX_RECORD).contains(&len) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "corrupt log length",
            ));
        }
        let mut bytes = vec![0; len];
        if !fill(&mut self.file, &mut bytes)? {
            return Ok(None);
        }
        Ok(Some(bytes))
    }
}

fn fill(file: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut read = 0;
    while read < buf.len() {
        match file.read(&mut buf[read..]) {
            Ok(0) => return Ok(false),
            Ok(n) => read += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(true)
}

#[derive(Debug, Default, PartialEq)]
pub struct Imported {
    pub frames: u64,
    pub events: u64,
    pub skipped: u64,
    pub finished: bool,
}

pub fn import(
    conn: &mut Connection,
    dir: &Path,
    now: i64,
    between: &mut dyn FnMut(&mut Connection) -> bool,
) -> io::Result<Imported> {
    let paths = segments(dir)?;
    let mut out = Imported::default();
    if paths.is_empty() {
        out.finished = true;
        return Ok(out);
    }
    let mut board = Switchboard::new();
    board.defer_projection(true);
    let mut edges = EdgeLog::new();
    let mut raw = Vec::new();
    let mut seq = journal::IMPORT_BASE;
    let mut since_chunk = 0;
    let mut last = i64::MIN;
    for path in &paths {
        let mut frames = Frames::open(path)?;
        loop {
            let bytes = match frames.next_frame() {
                Ok(Some(bytes)) => bytes,
                Ok(None) => break,
                Err(error) => {
                    eprintln!("switchboard: import stopped in {}: {error}", path.display());
                    break;
                }
            };
            seq += 1;
            out.frames += 1;
            since_chunk += 1;
            if bytes[1] != wire::USAGE_KIND {
                match wire::decode(&bytes) {
                    Ok(event) => {
                        last = last.max(event.at);
                        if journal::kept(&event.kind)
                            && event.at >= now.saturating_sub(journal::RETAIN_MS)
                        {
                            raw.push((seq, (board.owner(&event), event.clone())));
                        }
                        match &event.kind {
                            EventKind::Activity { active } => {
                                edges.push(event.at, Edge::Activity(*active));
                            }
                            EventKind::Focus(target) => {
                                edges.push(event.at, Edge::Focus(target.clone()));
                            }
                            _ => {}
                        }
                        board.apply(event);
                        out.events += 1;
                    }
                    Err(_) => out.skipped += 1,
                }
            }
            if since_chunk < CHUNK {
                continue;
            }
            since_chunk = 0;
            commit(conn, &mut board, &mut edges, &mut raw)?;
            if !between(conn) {
                return Ok(out);
            }
        }
    }
    // The old daemon's last run has no reconciliation, so agents it left open end with its log.
    let open: Vec<_> = board
        .agents()
        .filter(|a| a.ended_at.is_none())
        .filter_map(|a| a.process().map(|p| p.process_key()))
        .filter(|key| process::definitely_dead(*key))
        .collect();
    for key in open {
        board.apply(Event {
            at: last,
            kind: EventKind::ProcessDeath(key),
        });
    }
    board.apply(Event {
        at: now,
        kind: EventKind::Tick,
    });
    commit(conn, &mut board, &mut edges, &mut raw)?;
    let archive = dir.join("archive");
    std::fs::create_dir_all(&archive)?;
    for path in &paths {
        let Some(name) = path.file_name() else {
            continue;
        };
        std::fs::rename(path, archive.join(name))?;
    }
    out.finished = true;
    Ok(out)
}

fn commit(
    conn: &mut Connection,
    board: &mut Switchboard,
    edges: &mut EdgeLog,
    raw: &mut Vec<(i64, journal::Entry)>,
) -> io::Result<()> {
    journal::write_imported(conn, raw).map_err(io::Error::other)?;
    raw.clear();
    board.defer_projection(false);
    board.defer_projection(true);
    history::write(conn, &board.take_closed()).map_err(io::Error::other)?;
    let mut settled = board.take_settled();
    let new = edges.take_new();
    settled.activity = new.activity;
    settled.focus = new.focus;
    history::write_settled(conn, &settled).map_err(io::Error::other)?;
    board.prune(i64::MAX);
    Ok(())
}
