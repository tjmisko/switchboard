//! i3 and Sway.

use super::{Window, session::session_var};
use serde_json::Value;
use std::io;

const I3_MAGIC: &[u8; 6] = b"i3-ipc";
const I3_RUN_COMMAND: u32 = 0;
const I3_SUBSCRIBE: u32 = 2;
const I3_GET_TREE: u32 = 4;
const I3_MAX_REPLY: usize = 16 << 20;

pub(super) fn i3_socket() -> Option<std::path::PathBuf> {
    ["SWAYSOCK", "I3SOCK"]
        .into_iter()
        .find_map(session_var)
        .map(std::path::PathBuf::from)
}

fn i3_frame(kind: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(14 + payload.len());
    out.extend_from_slice(I3_MAGIC);
    out.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
    out.extend_from_slice(&kind.to_ne_bytes());
    out.extend_from_slice(payload);
    out
}

async fn i3_read_frame<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut R,
) -> io::Result<(u32, Vec<u8>)> {
    use tokio::io::AsyncReadExt;
    let mut header = [0u8; 14];
    reader.read_exact(&mut header).await?;
    if &header[..6] != I3_MAGIC {
        return Err(io::Error::other("bad i3 ipc magic"));
    }
    let len = u32::from_ne_bytes(header[6..10].try_into().unwrap()) as usize;
    let kind = u32::from_ne_bytes(header[10..14].try_into().unwrap());
    if len > I3_MAX_REPLY {
        return Err(io::Error::other("i3 ipc reply too large"));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    Ok((kind, payload))
}

#[cfg(unix)]
async fn i3_request(kind: u32, payload: &[u8]) -> io::Result<Vec<u8>> {
    use tokio::io::AsyncWriteExt;
    let path = i3_socket().ok_or_else(|| io::Error::other("no i3 socket"))?;
    let exchange = async {
        let mut stream = tokio::net::UnixStream::connect(path).await?;
        stream.write_all(&i3_frame(kind, payload)).await?;
        let (_, reply) = i3_read_frame(&mut stream).await?;
        Ok(reply)
    };
    tokio::time::timeout(std::time::Duration::from_millis(750), exchange).await?
}

#[cfg(unix)]
pub(super) async fn i3_tree() -> io::Result<Value> {
    let reply = i3_request(I3_GET_TREE, b"").await?;
    serde_json::from_slice(&reply).map_err(io::Error::other)
}

#[cfg(unix)]
pub(super) async fn focus_i3(address: &str) -> io::Result<()> {
    let valid =
        !address.is_empty() && address.len() <= 20 && address.bytes().all(|c| c.is_ascii_digit());
    if !valid {
        return Err(io::Error::other("invalid window address"));
    }
    let reply = i3_request(
        I3_RUN_COMMAND,
        format!("[con_id={address}] focus").as_bytes(),
    )
    .await?;
    let results: Value = serde_json::from_slice(&reply).map_err(io::Error::other)?;
    if results
        .as_array()
        .is_some_and(|r| !r.is_empty() && r.iter().all(|r| r["success"] == true))
    {
        return Ok(());
    }
    Err(io::Error::other("i3 focus failed"))
}

#[cfg(unix)]
pub(super) async fn watch_i3(changed: std::sync::Arc<tokio::sync::Notify>) {
    use tokio::io::AsyncWriteExt;
    loop {
        if let Some(path) = i3_socket()
            && let Ok(mut stream) = tokio::net::UnixStream::connect(path).await
            && stream
                .write_all(&i3_frame(I3_SUBSCRIBE, br#"["window","workspace"]"#))
                .await
                .is_ok()
        {
            while let Ok((kind, _)) = i3_read_frame(&mut stream).await {
                // Events carry the high bit; the subscribe reply does not.
                if kind & 0x8000_0000 != 0 {
                    changed.notify_one();
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

const I3_SCRATCHPAD_WORKSPACE: i64 = -99;

pub fn parse_i3_windows(tree: &Value) -> Vec<Window> {
    let mut out = Vec::new();
    collect_i3_windows(tree, 0, &mut out);
    out
}

fn collect_i3_windows(node: &Value, workspace: i64, out: &mut Vec<Window>) {
    let workspace = match node["type"].as_str() {
        Some("workspace") if node["name"] == "__i3_scratch" => I3_SCRATCHPAD_WORKSPACE,
        Some("workspace") => node["num"].as_i64().filter(|n| *n > 0).unwrap_or(0),
        _ => workspace,
    };
    let children: Vec<&Value> = ["nodes", "floating_nodes"]
        .into_iter()
        .flat_map(|key| node[key].as_array().into_iter().flatten())
        .collect();
    for child in &children {
        collect_i3_windows(child, workspace, out);
    }
    if !children.is_empty() || !matches!(node["type"].as_str(), Some("con" | "floating_con")) {
        return;
    }
    let (Some(id), true) = (
        node["id"].as_i64(),
        node["window"].is_number() || node["app_id"].is_string() || node["pid"].is_number(),
    ) else {
        return;
    };
    out.push(Window {
        address: id.to_string(),
        pid: node["pid"]
            .as_i64()
            .and_then(|p| i32::try_from(p).ok())
            .unwrap_or(0),
        class: node["app_id"]
            .as_str()
            .or_else(|| node["window_properties"]["class"].as_str())
            .unwrap_or("")
            .into(),
        title: node["name"].as_str().unwrap_or("").into(),
        tag: None,
        workspace,
        at: (
            node["rect"]["x"].as_i64().unwrap_or(0),
            node["rect"]["y"].as_i64().unwrap_or(0),
        ),
        focused: node["focused"] == true,
    });
}
