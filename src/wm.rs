/// Placeholder for the window-manager event source. For now it parks forever
/// so the spawned task neither panics nor busy-loops while the real
/// implementation is built out.
pub async fn poll_window_manager(_tx: tokio::sync::mpsc::Sender<crate::events::Event>) {
    std::future::pending::<()>().await;
}

pub async fn watch_layout(changed: std::sync::Arc<tokio::sync::Notify>) {
    use tokio::io::AsyncBufReadExt;
    loop {
        if let Some(path) = event_socket()
            && let Ok(stream) = tokio::net::UnixStream::connect(path).await
        {
            let mut lines = tokio::io::BufReader::new(stream).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let name = line
                    .split_once(">>")
                    .map_or(line.as_str(), |(name, _)| name);
                if matches!(
                    name,
                    "openwindow"
                        | "closewindow"
                        | "movewindow"
                        | "movewindowv2"
                        | "changefloatingmode"
                        | "moveworkspace"
                        | "moveworkspacev2"
                        | "renameworkspace"
                        | "activewindowv2"
                ) {
                    changed.notify_one();
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

fn event_socket() -> Option<std::path::PathBuf> {
    let runtime = std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?);
    let signature = std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE")?;
    Some(runtime.join("hypr").join(signature).join(".socket2.sock"))
}

pub async fn focus(address: &str) -> std::io::Result<()> {
    let valid = address.strip_prefix("0x").is_some_and(|s| {
        !s.is_empty() && s.len() <= 32 && s.bytes().all(|c| c.is_ascii_hexdigit())
    });
    if !valid {
        return Err(std::io::Error::other("invalid window address"));
    }
    let lua = format!("hl.dispatch(hl.dsp.focus({{ window = \"address:{address}\" }}))");
    if crate::terminal::command("hyprctl", &["eval", &lua])
        .await
        .is_ok()
    {
        return Ok(());
    }
    crate::terminal::command(
        "hyprctl",
        &["dispatch", "focuswindow", &format!("address:{address}")],
    )
    .await?;
    Ok(())
}
