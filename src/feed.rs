use crate::live::LiveView;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::watch;

pub async fn publish(mut rx: watch::Receiver<Arc<LiveView>>, path: PathBuf) {
    loop {
        let view = rx.borrow_and_update().clone();
        let dest = path.clone();
        let result = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
            let tmp = dest.with_extension("tmp");
            std::fs::write(&tmp, view.json().to_string())?;
            std::fs::rename(tmp, dest)
        }).await;
        match result {
            Ok(Ok(())) => if rx.changed().await.is_err() { return; },
            error => {
                eprintln!("feed publication failed: {error:?}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}
