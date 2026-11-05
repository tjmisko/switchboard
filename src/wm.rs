/// Placeholder for the window-manager event source. For now it parks forever
/// so the spawned task neither panics nor busy-loops while the real
/// implementation is built out.
pub async fn poll_window_manager(_tx: tokio::sync::mpsc::Sender<crate::events::Event>) {
    std::future::pending::<()>().await;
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
