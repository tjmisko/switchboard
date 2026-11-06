use crate::{
    agents::Agent,
    events::{Action, Hook},
    ingest::Query,
    live::status_name,
    spans::Evidence,
    view::{History, Window},
};
use tokio::sync::{mpsc, oneshot};

fn age(now: i64, start: i64) -> String {
    let secs = (now - start).max(0) / 1000;
    match secs {
        0..60 => format!("{secs}s"),
        60..3600 => format!("{}m", secs / 60),
        _ => format!("{}h{}m", secs / 3600, secs % 3600 / 60),
    }
}

fn line(e: &Evidence, now: i64) -> String {
    let writer = if e.writer.is_empty() {
        "root"
    } else {
        e.writer.as_str()
    };
    let call = e
        .correlation
        .as_deref()
        .map_or(String::new(), |c| format!(" call={c}"));
    format!(
        "{} writer={writer}{call} votes {} opened {} ago",
        e.kind,
        status_name(e.status),
        age(now, e.start)
    )
}

pub fn report(agent: &Agent, now: i64) -> String {
    let explained = agent.spans.explain();
    let printable = |text: &str| text.replace(|c: char| c.is_control(), " ");
    let mut out = format!(
        "pid {} {} {} {}\n",
        agent.process.pid,
        agent.process.harness.process_name(),
        printable(&agent.project),
        printable(&agent.title)
    );
    if let Some(end) = agent.ended_at {
        out += &format!("ended {} ago\n", age(now, end));
    }
    out += &format!(
        "session: {}\n",
        agent.session.as_deref().map_or("none".into(), printable)
    );
    out += &format!("status: {}", status_name(explained.status));
    let Some(deciding) = &explained.deciding else {
        out += "\ndecided by: no open evidence\n";
        return out;
    };
    out += &format!(" for {}\n", age(now, deciding.start));
    out += &format!("decided by: {}\n", line(deciding, now));
    for (heading, agrees) in [("agrees:", true), ("lost:", false)] {
        let rows: Vec<_> = explained
            .rest
            .iter()
            .filter(|e| (e.status == deciding.status) == agrees)
            .collect();
        if rows.is_empty() {
            continue;
        }
        out += &format!("{heading}\n");
        for e in rows {
            out += &format!("  {}\n", line(e, now));
        }
    }
    out
}

pub fn hook_note(hook: &Hook) -> Option<&'static str> {
    (hook.hint && hook.action == Action::RunEnd).then_some("pane title idle hint")
}

pub fn pick(history: &History, pid: i32) -> Option<&Agent> {
    history
        .agents
        .iter()
        .filter(|a| a.process.pid == pid)
        .max_by_key(|a| (a.ended_at.is_none(), a.observed_at))
}

pub async fn run(queries: &mpsc::Sender<Query>, argument: &str) -> String {
    let Ok(pid) = argument.trim().parse::<i32>() else {
        return "error: usage: explain PID\n".into();
    };
    let (reply, response) = oneshot::channel();
    let window = Window {
        day: String::new(),
        start: 0,
        end: i64::MAX,
    };
    if queries.send(Query { window, reply }).await.is_err() {
        return "error: store unavailable\n".into();
    }
    let Ok(history) = response.await else {
        return "error: store unavailable\n".into();
    };
    match pick(&history, pid) {
        Some(agent) => report(agent, chrono::Utc::now().timestamp_millis()),
        None => format!("error: no session with pid {pid}\n"),
    }
}
