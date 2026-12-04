//! The `switchboard` subcommands (not in the daemon).

use crate::bar::{Bar, Format};
use crate::{config, names, nav, present, utils, waybar};
use std::io;

#[cfg(target_os = "linux")]
pub const USAGE: &str = "switchboard [list | next | prev | attention | focus PID:STARTTIME | mode all|attention | pane-state GUI WINDOW PANE true|false | activity idle|active | explain [--tasks] PID | task ID service|work | query whoami [--pid PID] | query session ID|PID[:STARTTIME] [--json] [--v1] | query list [--project P] [--harness H] [--provider PR] [--status S] [--since T] [--until T] [--after CURSOR] [--limit N] [--json] [--v1] | bar [--follow] [--format json|waybar|polybar|text] [--slot 0..9] | watch | pick | stream | attach SELECTOR | pane-bind VALUE GUI WINDOW PANE | names path | config record nothing|history|dashboard | history rebuild | summarize SESSION | metrics | setup --check | setup --wait-accessibility SECONDS | setup --dashboard-url | display [status] | display mode chips|circles|toggle | focus-reader PID | rebuild operator --since YYYY-MM-DD | backfill --pid PID --start STARTTIME --boot BOOT --session ID DIR [RUN] | waybar refresh | waybar slot INDEX | waybar focus INDEX | waybar serve]\nNo arguments starts the daemon. HTTP: 127.0.0.1:8788.";
#[cfg(target_os = "macos")]
pub const USAGE: &str = "switchboard [list | next | prev | attention | focus PID:STARTTIME | mode all|attention | pane-state GUI WINDOW PANE true|false | activity idle|active | explain [--tasks] PID | task ID service|work | query whoami [--pid PID] | query session ID|PID[:STARTTIME] [--json] [--v1] | query list [--project P] [--harness H] [--provider PR] [--status S] [--since T] [--until T] [--after CURSOR] [--limit N] [--json] [--v1] | bar [--follow] [--format json|waybar|polybar|text] [--slot 0..9] | watch | pick | stream | attach SELECTOR | pane-bind VALUE GUI WINDOW PANE | names path | config record nothing|history|dashboard | history rebuild | summarize SESSION | metrics | setup --check | setup --wait-accessibility SECONDS | setup --dashboard-url | display [status] | display mode chips|circles|toggle | focus-reader PID | rebuild operator --since YYYY-MM-DD | backfill --pid PID --start STARTTIME --boot BOOT --session ID DIR [RUN] | waybar refresh | waybar slot INDEX | waybar focus INDEX | keys | ui]\nNo arguments starts the daemon. HTTP: 127.0.0.1:8788.";

pub async fn run(args: &[String]) -> io::Result<()> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match words.as_slice() {
        ["--help" | "-h", ..] => {
            println!("{USAGE}");
            Ok(())
        }
        ["query", rest @ ..] => {
            let code = crate::query_cli::run(rest);
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        ["backfill", ..] => crate::backfill::run(&args[1..]),
        ["bar", rest @ ..] => bar(rest).await,
        #[cfg(all(target_os = "linux", feature = "bar"))]
        ["ui"] => crate::board::run(),
        ["activity", state] => activity(state),
        #[cfg(feature = "attention")]
        ["focus-reader", pid] => crate::readers::focus(crate::readers::parse_pid(pid)?).await,
        #[cfg(feature = "attention")]
        ["focus-reader", ..] => Err(io::Error::other("focus-reader PID")),
        ["config", "record", value] => {
            let path = config::set_record(value)?;
            println!(
                "record {value} written to {}; restart the daemon to apply it",
                path.display()
            );
            Ok(())
        }
        ["config", ..] => Err(io::Error::other("config record nothing|history|dashboard")),
        #[cfg(feature = "history")]
        ["history", "rebuild"] => history_rebuild(),
        #[cfg(feature = "attention")]
        ["rebuild", "operator", "--since", date] => rebuild_operator(date),
        #[cfg(feature = "attention")]
        ["rebuild", ..] => Err(io::Error::other("rebuild operator --since YYYY-MM-DD")),
        ["summarize", session] => crate::summary::cli(session).await,
        ["summarize", ..] => Err(io::Error::other("summarize SESSION")),
        ["setup", rest @ ..] => crate::setup::run(rest).await,
        ["stream"] => crate::stream::run().await,
        ["attach", target] => crate::reattach::cli(target),
        ["attach", ..] => Err(io::Error::other("attach SELECTOR")),
        ["watch"] => utils::watch(config::feed_path(), std::time::Duration::from_millis(250)).await,
        ["pick"] => {
            let feed = read_feed()?;
            print!(
                "{}",
                crate::bar::format::pick::lines(&present::cells(&feed, &present::Projects::load(), now()))
            );
            Ok(())
        }
        ["display"] | ["display", "status"] => {
            println!("{}", present::mode()?);
            Ok(())
        }
        ["display", "mode", mode] => {
            println!("{}", present::set_mode(mode)?);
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
    let event =
        crate::model::events::Event::now(crate::model::events::EventKind::Activity { active });
    let bytes = crate::wire::encode(&event)?;
    let socket = std::os::unix::net::UnixDatagram::unbound()?;
    socket.set_nonblocking(true)?;
    socket.send_to(&bytes, config::hooks_socket())?;
    Ok(())
}

fn read_feed() -> io::Result<present::Feed> {
    present::read(&config::feed_path())
}

fn now() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

const BAR_USAGE: &str = "bar [--follow] [--format json|waybar|polybar|text] [--slot 0..9]";

fn parse_bar(args: &[&str]) -> io::Result<(Bar, bool)> {
    let mut bar = Bar::default();
    let mut follow = false;
    let mut args = args.iter().copied();
    while let Some(arg) = args.next() {
        match arg {
            "--follow" => follow = true,
            // The older spelling of `--format polybar`.
            "polybar" => bar.format = Format::Polybar,
            "--format" => bar.format = args.next().and_then(Format::parse).ok_or_else(|| io::Error::other(BAR_USAGE))?,
            "--slot" => {
                let slot = args.next().and_then(|n| n.parse().ok()).filter(|n| *n < 10);
                bar.slot = Some(slot.ok_or_else(|| io::Error::other(BAR_USAGE))?);
            }
            _ => return Err(io::Error::other(BAR_USAGE)),
        }
    }
    Ok((bar, follow))
}

async fn bar(args: &[&str]) -> io::Result<()> {
    use io::Write;
    let (bar, follow) = parse_bar(args)?;
    if follow {
        return crate::bar::follow::run(&config::feed_path(), bar, present::read, |line| writeln!(io::stdout(), "{line}")).await;
    }
    let feed = read_feed()?;
    println!("{}", bar.show(&feed, present::live_owner(&feed).is_some()));
    Ok(())
}

fn refresh() -> io::Result<()> {
    let stamp = chrono::Utc::now().timestamp_millis().to_string();
    config::atomic(
        &config::runtime_dir().join("waybar.refresh"),
        stamp.as_bytes(),
    )
}

fn slot(index: &str) -> io::Result<()> {
    print!("{}", waybar::slot(parse_index(index)?)?);
    Ok(())
}

async fn focus(index: &str) -> io::Result<()> {
    let selector = waybar::slot_selector(parse_index(index)?)?;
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

#[cfg(feature = "history")]
fn history_rebuild() -> io::Result<()> {
    let projects = crate::claude::paths::projects();
    let mut conn = crate::history::open(&config::history_path()).map_err(io::Error::other)?;
    conn.busy_timeout(std::time::Duration::from_secs(10))
        .map_err(io::Error::other)?;
    let report =
        crate::history::rebuild::rebuild(&mut conn, &projects, now()).map_err(io::Error::other)?;
    println!(
        "rebuilt {} sessions: {} subagents into {} bursts, {} tool waits; {} workflow workers kept; {} legacy rows left without a transcript",
        report.sessions,
        report.children,
        report.bursts,
        report.waits,
        report.workers,
        report.missing
    );
    Ok(())
}

#[cfg(feature = "attention")]
fn rebuild_operator(date: &str) -> io::Result<()> {
    let window = crate::view::Window::local(date)
        .ok_or_else(|| io::Error::other("date must be YYYY-MM-DD"))?;
    let mut conn = crate::history::open(&config::history_path()).map_err(io::Error::other)?;
    conn.busy_timeout(std::time::Duration::from_secs(10))
        .map_err(io::Error::other)?;
    let settings = crate::model::ingest::operator_rules();
    let report = crate::history::operator::rebuild(&mut conn, window.start, now(), settings)
        .map_err(io::Error::other)?;
    println!(
        "rebuilt {} operator rows over {} days",
        report.rows, report.days
    );
    Ok(())
}
