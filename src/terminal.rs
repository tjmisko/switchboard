use serde_json::Value;
use std::{io, time::Duration};

pub async fn command(program: &str, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_millis(750), cmd.output()).await??;
    if !out.status.success() { return Err(io::Error::other(format!("{program} failed"))); }
    Ok(out.stdout)
}

pub async fn panes() -> io::Result<Value> {
    serde_json::from_slice(&command("wezterm", &["cli", "--no-auto-start", "list", "--format", "json"]).await?)
        .map_err(io::Error::other)
}

pub fn tty_number(path: &str) -> Option<i32> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(path).ok()?.rdev();
    Some(dev as i32)
}
