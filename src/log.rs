use crate::{events::Event, switchboard::Switchboard, wire};
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

pub struct Log {
    dir: PathBuf,
    day: String,
    file: Option<File>,
}

impl Log {
    pub fn recover(dir: &Path) -> io::Result<(Self, Switchboard)> {
        std::fs::create_dir_all(dir)?;
        let mut paths: Vec<_> = std::fs::read_dir(dir)?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|s| s == "sblog"))
            .collect();
        paths.sort();
        let mut board = Switchboard::new();
        for (i, path) in paths.iter().enumerate() {
            let mut file = OpenOptions::new().read(true).write(true).open(path)?;
            let size = file.metadata()?.len();
            let mut offset = 0;
            while offset < size {
                let mut prefix = [0; 4];
                let partial = if size - offset < 4 {
                    true
                } else {
                    file.read_exact(&mut prefix)?;
                    let len = u32::from_le_bytes(prefix) as usize;
                    if !(10..=wire::MAX_RECORD).contains(&len) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "corrupt log length",
                        ));
                    }
                    if size - offset - 4 < len as u64 {
                        true
                    } else {
                        let mut bytes = vec![0; len];
                        file.read_exact(&mut bytes)?;
                        if bytes[1] != wire::USAGE_KIND {
                            board.apply(wire::decode(&bytes)?);
                        }
                        offset += 4 + len as u64;
                        false
                    }
                };
                if partial {
                    if i + 1 != paths.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "incomplete non-final log segment",
                        ));
                    }
                    file.set_len(offset)?;
                    file.seek(SeekFrom::Start(offset))?;
                    file.sync_data()?;
                    break;
                }
            }
        }
        board.take_closed();
        board.take_settled();
        let day = paths
            .last()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        Ok((
            Self {
                dir: dir.into(),
                day,
                file: None,
            },
            board,
        ))
    }

    pub fn append(&mut self, events: &[Event]) -> io::Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        let today = chrono::Utc::now().format("%Y-%m-%d").to_string();
        let day = today.max(self.day.clone());
        if self.day != day || self.file.is_none() {
            let path = self.dir.join(format!("{day}.sblog"));
            self.file = Some(OpenOptions::new().create(true).append(true).open(path)?);
            self.day = day;
        }
        let mut batch = Vec::new();
        for event in events.iter().filter(|e| {
            !matches!(
                e.kind,
                crate::events::EventKind::Placement(_)
                    | crate::events::EventKind::Named { .. }
                    | crate::events::EventKind::HerdrStatus(_)
                    | crate::events::EventKind::Usage(_)
            )
        }) {
            let bytes = wire::encode(event)?;
            batch.extend((bytes.len() as u32).to_le_bytes());
            batch.extend(bytes);
        }
        if batch.is_empty() {
            return Ok(());
        }
        let file = self.file.as_mut().unwrap();
        file.write_all(&batch)?;
        file.sync_data()?;
        File::open(&self.dir)?.sync_all()
    }
}
