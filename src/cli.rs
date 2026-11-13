use crate::{config, feed, names, nav, utils, waybar};
use std::io;

#[cfg(target_os = "linux")]
pub const USAGE: &str = "switchboard [list | next | prev | attention | focus PID:STARTTIME | mode all|attention | pane-state GUI WINDOW PANE true|false | activity idle|active | explain PID | bar [polybar] | watch | pick | stream | pane-bind VALUE GUI WINDOW PANE | names path | config record nothing|history|dashboard | metrics | waybar serve]\nNo arguments starts the daemon. HTTP: 127.0.0.1:8788.";
#[cfg(target_os = "macos")]
pub const USAGE: &str = "switchboard [list | next | prev | attention | focus PID:STARTTIME | mode all|attention | pane-state GUI WINDOW PANE true|false | activity idle|active | explain PID | bar [polybar] | watch | pick | stream | pane-bind VALUE GUI WINDOW PANE | names path | config record nothing|history|dashboard | metrics | keys | ui]\nNo arguments starts the daemon. HTTP: 127.0.0.1:8788.";

pub async fn run(args: &[String]) -> io::Result<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["--help" | "-h", ..] => {
            println!("{USAGE}");
            Ok(())
        }
        ["backfill", ..] => crate::backfill::run(&args[1..]),
        ["bar"] => bar(),
        ["bar", "polybar"] => {
            println!("{}", feed::polybar(&read_view()?, &waybar::projects()));
            Ok(())
        }
        ["activity", state] => activity(state),
        ["config", "record", value] => {
            let path = config::set_record(value)?;
            println!("record {value} written to {}; restart the daemon to apply it", path.display());
            Ok(())
        }
        ["config", ..] => Err(io::Error::other("config record nothing|history|dashboard")),
        ["stream"] => crate::stream::run().await,
        ["watch"] => {
            utils::watch(config::feed_path(), std::time::Duration::from_millis(250)).await
        }
        ["pick"] => {
            print!("{}", feed::pick(&read_view()?, &waybar::projects()));
            Ok(())
        }
        ["display"] | ["display", "status"] => {
            println!("{}", waybar::mode()?);
            Ok(())
        }
        ["display", "mode", mode] => {
            println!("{}", waybar::set_mode(mode)?);
            Ok(())
        }
        ["display", ..] => Err(io::Error::other(
            "display status | display mode chips|circles|toggle",
        )),
        ["names", "path"] => {
            println!("{}", names::path().display());
            Ok(())
        }
        ["waybar", "refresh"] => refresh(),
        #[cfg(target_os = "linux")]
        ["waybar", "serve"] => waybar::run()
            .await
            .map_err(|error| io::Error::other(format!("Waybar publisher: {error}"))),
        ["waybar", "slot", index] => slot(index),
        ["waybar", "focus", index] => focus(index).await,
        command => send(&command.join(" ")).await,
    }
}

fn activity(state: &str) -> io::Result<()> {
    let active = match state {
        "active" => true,
        "idle" => false,
        _ => return Err(io::Error::other("activity idle|active")),
    };
    let event = crate::events::Event::now(crate::events::EventKind::Activity { active });
    let bytes = crate::wire::encode(&event)?;
    let socket = std::os::unix::net::UnixDatagram::unbound()?;
    socket.set_nonblocking(true)?;
    socket.send_to(&bytes, config::hooks_socket())?;
    Ok(())
}

fn read_view() -> io::Result<serde_json::Value> {
    let bytes = std::fs::read(config::feed_path())?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

fn bar() -> io::Result<()> {
    let view = read_view()?;
    println!("{}", feed::bar(&view));
    Ok(())
}

fn refresh() -> io::Result<()> {
    let stamp = chrono::Utc::now().timestamp_millis().to_string();
    waybar::atomic(
        &config::runtime_dir().join("waybar.refresh"),
        stamp.as_bytes(),
    )
}

fn slot(index: &str) -> io::Result<()> {
    print!("{}", waybar::slot(parse_index(index)?)?);
    Ok(())
}

async fn focus(index: &str) -> io::Result<()> {
    let row: serde_json::Value =
        serde_json::from_str(&waybar::slot(parse_index(index)?)?).unwrap_or_default();
    let selector = row["selector"]
        .as_str()
        .ok_or_else(|| io::Error::other("slot unavailable"))?;
    let response = nav::client(&config::commands_socket(), &format!("focus {selector}")).await?;
    if response != "ok\n" {
        return Err(io::Error::other(response.trim_end().to_owned()));
    }
    print!("{response}");
    Ok(())
}

async fn send(command: &str) -> io::Result<()> {
    let response = nav::client(&config::commands_socket(), command).await?;
    if response.starts_with("error:") {
        return Err(io::Error::other(response.trim_end().to_owned()));
    }
    print!("{response}");
    Ok(())
}

fn parse_index(index: &str) -> io::Result<usize> {
    index.parse().map_err(io::Error::other)
}
