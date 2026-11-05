use serde_json::Value;
use std::{io, time::Duration};

pub async fn command(program: &str, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new(program);
    cmd.args(args);
    output(cmd).await
}

async fn output(mut cmd: tokio::process::Command) -> io::Result<Vec<u8>> {
    cmd.kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_millis(750), cmd.output()).await??;
    if !out.status.success() {
        return Err(io::Error::other("desktop command failed"));
    }
    Ok(out.stdout)
}

pub async fn panes() -> io::Result<Value> {
    panes_for(None).await
}

pub async fn wezterm(socket: Option<&std::path::Path>, args: &[&str]) -> io::Result<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("wezterm");
    cmd.args(["cli", "--no-auto-start"]).args(args);
    if let Some(socket) = socket {
        cmd.env("WEZTERM_UNIX_SOCKET", socket);
    }
    output(cmd).await
}

pub async fn panes_for(socket: Option<&std::path::Path>) -> io::Result<Value> {
    serde_json::from_slice(&wezterm(socket, &["list", "--format", "json"]).await?)
        .map_err(io::Error::other)
}

pub fn tty_number(path: &str) -> Option<i32> {
    use std::os::unix::fs::MetadataExt;
    let dev = std::fs::metadata(path).ok()?.rdev();
    Some(dev as i32)
}
