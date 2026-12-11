//! Implementation for `switchboard query` CLI: whoami, session, and list.

use serde_json::{Value, json};
use std::io::Write;

pub const VERSION: u64 = 1;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_NOT_FOUND: i32 = 3;
pub const EXIT_UNAVAILABLE: i32 = 4;
#[cfg(feature = "history")]
const DB_BUSY: std::time::Duration = std::time::Duration::from_millis(50);
const MAX_DEPTH: usize = 64;

#[derive(Debug, PartialEq)]
pub enum Whoami {
    Found(Value),
    NotFound,
    Unavailable,
}

pub struct Host<'a> {
    pub boot: u128,
    pub stat: &'a dyn Fn(i32) -> Option<(i32, u64)>,
    pub env: &'a dyn Fn(&str) -> Option<String>,
}

fn boot_hex(boot: u128) -> String {
    format!("{boot:032x}")
}

fn publisher_alive(feed: &Value, host: &Host) -> bool {
    let (Some(pid), Some(started), Some(boot)) = (
        feed["publisher_pid"]
            .as_i64()
            .and_then(|p| i32::try_from(p).ok()),
        feed["publisher_started"].as_u64(),
        feed["publisher_boot"].as_str(),
    ) else {
        return false;
    };
    boot == boot_hex(host.boot)
        && (host.stat)(pid).is_some_and(|(_, starttime)| starttime == started)
}

fn answer(row: &Value) -> Value {
    json!({
        "v": VERSION,
        "harness": row.get("harness").filter(|h| h.is_string()).unwrap_or(&row["agent"]),
        "provider": row["provider"],
        "model": row["model"],
        "session": row["session"],
        "parent": row["parent"],
        "subagent": null,
    })
}

pub fn whoami_live(feed: Option<&str>, start: i32, explicit: bool, host: &Host) -> Whoami {
    let Some(feed) = feed.and_then(|text| serde_json::from_str::<Value>(text).ok()) else {
        return Whoami::Unavailable;
    };
    let Some(rows) = feed["targets"].as_array() else {
        return Whoami::Unavailable;
    };
    if feed["v"].as_u64().is_none_or(|v| v < 2) || !publisher_alive(&feed, host) {
        return Whoami::Unavailable;
    }
    let boot = boot_hex(host.boot);
    let mut pid = start;
    for _ in 0..MAX_DEPTH {
        if pid <= 0 {
            break;
        }
        let Some((ppid, starttime)) = (host.stat)(pid) else {
            break;
        };
        let hit = rows.iter().find(|row| {
            row["pid"].as_i64() == Some(i64::from(pid))
                && row["starttime"].as_u64() == Some(starttime)
                && row["boot"].as_str() == Some(boot.as_str())
        });
        if let Some(row) = hit {
            return Whoami::Found(answer(row));
        }
        if pid == 1 {
            break;
        }
        pid = ppid;
    }
    if explicit {
        return Whoami::NotFound;
    }
    for (name, _) in crate::Harness::session_envs() {
        let Some(session) = (host.env)(name).filter(|s| !s.is_empty()) else {
            continue;
        };
        if let Some(row) = rows
            .iter()
            .find(|row| row["session"].as_str() == Some(session.as_str()))
        {
            return Whoami::Found(answer(row));
        }
    }
    Whoami::NotFound
}

fn fail(json: bool, code: i32, message: &str) -> i32 {
    if json {
        println!("{}", error(message));
    } else {
        eprintln!("error: {message}");
    }
    code
}

fn error(message: &str) -> Value {
    json!({"v": VERSION, "error": message})
}

#[cfg(feature = "history")]
fn fail_as(v: u32, json: bool, code: i32, message: &str) -> i32 {
    if json {
        println!("{}", json!({"v": v, "error": message}));
    } else {
        eprintln!("error: {message}");
    }
    code
}

fn parse_pid(text: &str) -> Option<i32> {
    text.parse::<i32>().ok().filter(|p| *p > 0)
}

#[cfg(feature = "history")]
fn whoami_db(explicit: bool) -> Option<Value> {
    if explicit {
        return None;
    }
    let conn =
        crate::history::query::open_read_only_within(&crate::config::history_path(), DB_BUSY)
            .ok()?;
    crate::history::query::whoami_from_env(&conn, |name| std::env::var(name).ok())
}

#[cfg(not(feature = "history"))]
fn whoami_db(_explicit: bool) -> Option<Value> {
    None
}

fn whoami(args: &[&str]) -> i32 {
    let mut explicit = None;
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        match *arg {
            "--pid" => {
                let Some(pid) = rest.next().and_then(|v| parse_pid(v)) else {
                    return fail(true, EXIT_USAGE, "whoami [--pid PID] needs a positive pid");
                };
                explicit = Some(pid);
            }
            other => {
                return fail(
                    true,
                    EXIT_USAGE,
                    &format!("unknown whoami argument {other:?}; whoami [--pid PID]"),
                );
            }
        }
    }
    match whoami_lookup(explicit) {
        Ok(found) => {
            println!("{found}");
            0
        }
        Err(code) => code,
    }
}

pub fn whoami_lookup(pid: Option<i32>) -> Result<Value, i32> {
    let explicit = pid.is_some();
    let start =
        pid.unwrap_or_else(|| rustix::process::getppid().map_or(0, |p| p.as_raw_nonzero().get()));
    let feed = std::fs::read_to_string(crate::config::feed_path()).ok();
    let stat = |pid: i32| {
        crate::sys::stat(pid)
            .ok()
            .flatten()
            .map(|s| (s.ppid, s.starttime))
    };
    let env = |name: &str| std::env::var(name).ok();
    let host = Host {
        boot: crate::sys::boot_id(),
        stat: &stat,
        env: &env,
    };
    match whoami_live(feed.as_deref(), start, explicit, &host) {
        Whoami::Unavailable => Err(EXIT_UNAVAILABLE),
        Whoami::Found(value) => Ok(value),
        Whoami::NotFound => whoami_db(explicit).ok_or(EXIT_NOT_FOUND),
    }
}

#[cfg(feature = "history")]
mod stored {
    use super::*;
    use crate::history::query;

    fn parse_time(text: &str) -> Result<i64, String> {
        if let Ok(ms) = text.parse::<i64>() {
            return Ok(ms);
        }
        if let Ok(at) = chrono::DateTime::parse_from_rfc3339(text) {
            return Ok(at.timestamp_millis());
        }
        if let Ok(day) = chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d") {
            return Ok(day
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .timestamp_millis());
        }
        Err(format!(
            "invalid time {text:?}, expected epoch milliseconds, RFC 3339 or YYYY-MM-DD"
        ))
    }

    fn at(ms: &Value) -> String {
        ms.as_i64()
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map_or_else(|| "-".into(), |t| t.format("%Y-%m-%d %H:%M:%S").to_string())
    }

    fn span(ms: i64) -> String {
        let s = ms / 1000;
        match s {
            0..60 => format!("{s}s"),
            60..3600 => format!("{}m{:02}s", s / 60, s % 60),
            _ => format!("{}h{:02}m", s / 3600, s % 3600 / 60),
        }
    }

    fn dollars(micros: &Value, complete: &Value) -> String {
        if complete.is_null() {
            return String::new();
        }
        match micros.as_i64() {
            None => "  cost unpriced".into(),
            Some(m) if complete.as_bool() == Some(false) => {
                format!("  cost ${:.2}+", m as f64 / 1e6)
            }
            Some(m) => format!("  cost ${:.2}", m as f64 / 1e6),
        }
    }

    fn text(value: &Value) -> &str {
        value.as_str().unwrap_or("-")
    }

    pub fn session_text(v: &Value) -> String {
        let mut out = String::new();
        let process = &v["process"];
        out += &format!("session   {}\n", text(&v["session"]));
        if !process.is_null() {
            out += &format!(
                "process   {}:{}  {}  {}  {}\n",
                process["pid"],
                process["starttime"],
                text(&process["harness"]),
                text(&process["project"]),
                text(&process["title"])
            );
        }
        if v["provider"].is_string() || v["model"].is_string() {
            out += &format!("model     {} {}\n", text(&v["provider"]), text(&v["model"]));
        }
        if let Some(parent) = v["parent"].as_object() {
            out += &format!(
                "parent    {} ({})\n",
                parent["session"].as_str().unwrap_or("-"),
                parent["kind"].as_str().unwrap_or("-")
            );
        }
        if v["cwd"].is_string() {
            out += &format!("cwd       {}\n", text(&v["cwd"]));
        }
        let sessions = v["sessions"].as_array().map_or(0, Vec::len);
        if sessions > 1 {
            out += &format!("resumed   {sessions} sessions in this process\n");
        }
        let runs = &v["runs"];
        out += &format!(
            "seen      {} .. {} UTC  ({} runs)\n",
            at(&runs["first_seen"]),
            at(&runs["last_seen"]),
            runs["count"]
        );
        for status in runs["by_status"].as_array().into_iter().flatten() {
            out += &format!(
                "  {:<12} {}\n",
                text(&status["status"]),
                span(status["ms"].as_i64().unwrap_or(0))
            );
        }
        let usage = &v["usage"];
        out += &format!(
            "usage     in {}  out {}  cache read {}  cache create {}{}\n",
            usage["input"],
            usage["output"],
            usage["cache_read"],
            usage["cache_create"],
            dollars(&usage["cost_micros"], &usage["cost_complete"])
        );
        for model in usage["models"].as_array().into_iter().flatten() {
            out += &format!(
                "  {}  {} messages  in {}  out {}{}\n",
                text(&model["model"]),
                model["messages"],
                model["input"],
                model["output"],
                dollars(&model["cost_micros"], &model["cost_complete"])
            );
        }
        let tools = &v["tools"];
        out += &format!(
            "tools     {} calls ({})  {} waits ({})\n",
            tools["calls"]["count"],
            span(tools["calls"]["ms"].as_i64().unwrap_or(0)),
            tools["waits"]["count"],
            span(tools["waits"]["ms"].as_i64().unwrap_or(0))
        );
        for group in tools["calls"]["by_category"]
            .as_array()
            .into_iter()
            .flatten()
        {
            out += &format!(
                "  {:<12} {} ({})\n",
                text(&group["category"]),
                group["count"],
                span(group["ms"].as_i64().unwrap_or(0))
            );
        }
        out += &format!("children  {}\n", v["children"]["count"]);
        out
    }

    pub fn list_text(v: &Value) -> String {
        let mut out = String::new();
        for row in v["sessions"].as_array().into_iter().flatten() {
            out += &format!(
                "{}  {:<9} {:<10} {:<20} {}\n",
                at(&row["last_seen"]),
                text(&row["harness"]),
                text(&row["status"]),
                text(&row["project"]),
                text(&row["session"])
            );
        }
        match v["next"].as_str() {
            Some(next) => out += &format!("more: --after {next}\n"),
            None if out.is_empty() => out += "no sessions\n",
            None => {}
        }
        out
    }

    fn version_of(args: &[&str]) -> u32 {
        if args.contains(&"--v1") {
            query::V1
        } else {
            query::VERSION
        }
    }

    fn open(v: u32, json: bool) -> Result<rusqlite::Connection, i32> {
        query::open_read_only(&crate::config::history_path()).map_err(|e| fail_as(v, json, 1, &e))
    }

    pub fn session(args: &[&str]) -> i32 {
        let json = args.contains(&"--json");
        let v = version_of(args);
        let rest: Vec<&&str> = args
            .iter()
            .filter(|a| **a != "--json" && **a != "--v1")
            .collect();
        let [target] = rest.as_slice() else {
            return fail_as(
                v,
                json,
                EXIT_USAGE,
                "session <session-id | pid[:starttime]> [--json] [--v1]",
            );
        };
        let conn = match open(v, json) {
            Ok(conn) => conn,
            Err(code) => return code,
        };
        let value = query::lookup_as(&conn, target, v);
        let value = match (
            query::is_error(&value),
            value["found"].as_bool(),
            value["session"].as_str(),
        ) {
            (false, Some(true), Some(session)) => query::session_stats_cached_as(&conn, session, v),
            _ => value,
        };
        finish(json, &value, session_text)
    }

    fn finish(json: bool, value: &Value, text: fn(&Value) -> String) -> i32 {
        let code = match (query::is_error(value), value["found"].as_bool()) {
            (true, _) => 1,
            (_, Some(false)) => EXIT_NOT_FOUND,
            _ => 0,
        };
        let mut stdout = std::io::stdout().lock();
        if json {
            let _ = writeln!(stdout, "{value}");
            return code;
        }
        match code {
            0 => {
                let _ = write!(stdout, "{}", text(value));
            }
            1 => eprintln!("error: {}", text_of(value)),
            _ => eprintln!("not found: {}", value["query"].as_str().unwrap_or_default()),
        }
        code
    }

    fn text_of(value: &Value) -> &str {
        value["error"].as_str().unwrap_or_default()
    }

    pub fn list(args: &[&str]) -> i32 {
        let json = args.contains(&"--json");
        let v = version_of(args);
        let mut q = query::ListQuery::default();
        let mut rest = args.iter().filter(|a| **a != "--json" && **a != "--v1");
        while let Some(flag) = rest.next() {
            let usage = |message: String| fail_as(v, json, EXIT_USAGE, &message);
            let Some(value) = rest.next() else {
                return usage(format!("{flag} needs a value"));
            };
            match *flag {
                "--project" => q.project = Some(value.to_string()),
                "--harness" => q.harness = Some(value.to_string()),
                "--provider" if v >= 2 => q.provider = Some(value.to_string()),
                "--status" => q.status = Some(value.to_string()),
                "--after" => q.after = Some(value.to_string()),
                "--since" => match parse_time(value) {
                    Ok(ms) => q.since = Some(ms),
                    Err(e) => return usage(e),
                },
                "--until" => match parse_time(value) {
                    Ok(ms) => q.until = Some(ms),
                    Err(e) => return usage(e),
                },
                "--limit" => match value.parse::<usize>() {
                    Ok(n) => q.limit = Some(n),
                    Err(_) => return usage(format!("invalid limit {value:?}")),
                },
                other => return usage(format!("unknown list argument {other:?}")),
            }
        }
        let conn = match open(v, json) {
            Ok(conn) => conn,
            Err(code) => return code,
        };
        finish(json, &query::list_as(&conn, &q, v), list_text)
    }
}

#[cfg(feature = "history")]
use stored::{list, session};

#[cfg(not(feature = "history"))]
fn session(args: &[&str]) -> i32 {
    fail(
        args.contains(&"--json"),
        1,
        "this build has no history feature",
    )
}

#[cfg(not(feature = "history"))]
fn list(args: &[&str]) -> i32 {
    fail(
        args.contains(&"--json"),
        1,
        "this build has no history feature",
    )
}

pub fn run(args: &[&str]) -> i32 {
    let code = match args {
        ["whoami", rest @ ..] => whoami(rest),
        ["session", rest @ ..] => session(rest),
        ["list", rest @ ..] => list(rest),
        _ => fail(
            args.contains(&"--json"),
            EXIT_USAGE,
            "query whoami [--pid PID] | session <session-id | pid[:starttime]> [--json] [--v1] | list [--project P] [--harness H] [--provider PR] [--status S] [--since T] [--until T] [--after CURSOR] [--limit N] [--json] [--v1]",
        ),
    };
    let _ = std::io::stdout().flush();
    code
}
