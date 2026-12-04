//! Explains a session's status and tasks with in-process evidence.

use crate::{
    model::agents::Agent,
    model::ingest::Query,
    model::spans::{Evidence, Spans},
    model::status::Status,
    model::tasks::{Classifier, Decided, TaskId},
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
        e.status.name(),
        age(now, e.start)
    )
}

pub fn report(agent: &Agent, now: i64) -> String {
    let explained = agent.spans.explain();
    let printable = |text: &str| text.replace(|c: char| c.is_control(), " ");
    let who = match agent.key() {
        crate::model::agents::AgentKey::Process(key) => format!("pid {}", key.pid),
        crate::model::agents::AgentKey::Reported { serial } => format!("reported {serial}"),
    };
    let mut out = format!(
        "{who} {} {} {}\n",
        agent.harness.name(),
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
    out += &format!("status: {}", explained.status.name());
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
    if explained.status == Status::Idle && agent.spans.idle_hint {
        out += "pane title idle hint\n";
    }
    out
}

pub fn pick(history: &History, pid: i32) -> Option<&Agent> {
    history
        .agents
        .iter()
        .filter(|a| a.process().is_some_and(|p| p.pid == pid))
        .max_by_key(|a| (a.ended_at.is_none(), a.observed_at))
}

pub fn report_tasks(agent: &Agent, classifier: &Classifier, now: i64) -> String {
    let printable = |text: &str| text.replace(|c: char| c.is_control(), " ");
    let who = match agent.key() {
        crate::model::agents::AgentKey::Process(key) => format!("pid {}", key.pid),
        crate::model::agents::AgentKey::Reported { serial } => format!("reported {serial}"),
    };
    let mut out = format!(
        "{who} {} {} {}\n",
        agent.harness.name(),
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
    let wakes = agent.harness.rules().wakes;
    out += &tasks_section(&agent.spans, wakes, classifier, now);
    for (session, spans) in agent
        .previous
        .iter()
        .filter(|(_, spans)| !spans.tasks.tasks().is_empty())
    {
        out += &format!("previous session: {}\n", printable(session));
        out += &tasks_section(spans, wakes, classifier, now);
    }
    out
}

fn task_id(id: &TaskId) -> String {
    match id {
        TaskId::Harness(id) => id.replace(|c: char| c.is_control(), " "),
        TaskId::Process(key) => format!("{}:{}", key.pid, key.starttime),
    }
}

fn tasks_section(spans: &Spans, wakes: bool, classifier: &Classifier, now: i64) -> String {
    let printable = |text: &str| text.replace(|c: char| c.is_control(), " ");
    let tasks = &spans.tasks;
    let asking = spans.explain().status == Status::Permission;
    let (candidate, decided) = tasks.status_candidate(asking, wakes, classifier);
    let decided = match decided {
        Decided::Asking => "asking".into(),
        Decided::Turn => "turn".into(),
        Decided::Agent(id) => format!("agent task {}", task_id(&id)),
        Decided::Work(id, signal) => format!("work task {}, role by {signal:?}", task_id(&id)),
        Decided::Timer(id) => format!("timer task {}", task_id(&id)),
        Decided::NoWake(id) => format!("harness does not wake, work task {}", task_id(&id)),
        Decided::NoWork => "no open work task".into(),
        Decided::NoTasks => "no open task".into(),
    };
    let mut out = format!("candidate: {candidate:?} decided by {decided}\n");
    for task in tasks.tasks() {
        let pid = task
            .pid
            .map_or(String::new(), |key| format!(" pid {}", key.pid));
        let state = match task.end {
            None => format!("open {}", age(now, task.start)),
            Some((end, reason)) => format!("ended {reason:?} {} ago", age(now, end)),
        };
        let (role, signal) = tasks.role(task, classifier);
        let command = task
            .command
            .as_deref()
            .map_or(String::new(), |c| format!("  \"{}\"", printable(c)));
        let source = task.service.as_ref().map_or(String::new(), |service| {
            format!(
                " source {} {} {}",
                printable(&service.source),
                printable(&service.name),
                service.state.name()
            )
        });
        out += &format!(
            "  {} {:?} {:?}{pid} {state}  role {role:?} by {signal:?}{source}{command}\n",
            task_id(&task.id),
            task.kind,
            task.origin
        );
    }
    let mut observed: Vec<_> = tasks
        .observed_processes()
        .filter(|(key, _)| {
            !tasks
                .tasks()
                .iter()
                .any(|task| task.end.is_none() && task.pid == Some(**key))
        })
        .collect();
    if observed.is_empty() {
        return out;
    }
    observed.sort_by_key(|(key, process)| (process.start, key.pid));
    out += "observed:\n";
    for (key, process) in observed {
        let class = if tasks.infrastructure(key) {
            "infrastructure"
        } else if tasks.in_turn() {
            "in turn"
        } else {
            "other"
        };
        let command = process
            .command
            .as_deref()
            .map_or(String::new(), |c| format!("  \"{}\"", printable(c)));
        out += &format!("  pid {} {class} {:?}{command}\n", key.pid, process.origin);
    }
    out
}

pub async fn run(queries: &mpsc::Sender<Query>, argument: &str, classifier: &Classifier) -> String {
    let words: Vec<&str> = argument.split_whitespace().collect();
    let (tasks, pid) = match words.as_slice() {
        ["--tasks", pid] => (true, *pid),
        [pid] => (false, *pid),
        _ => (false, ""),
    };
    let Ok(pid) = pid.parse::<i32>() else {
        return "error: usage: explain [--tasks] PID\n".into();
    };
    let (reply, response) = oneshot::channel();
    let window = Window {
        day: String::new(),
        start: 0,
        end: i64::MAX,
    };
    if queries.send(Query::new(window, reply)).await.is_err() {
        return "error: store unavailable\n".into();
    }
    let Ok(history) = response.await else {
        return "error: store unavailable\n".into();
    };
    match pick(&history, pid) {
        Some(agent) if tasks => {
            report_tasks(agent, classifier, chrono::Utc::now().timestamp_millis())
        }
        Some(agent) => report(agent, chrono::Utc::now().timestamp_millis()),
        None => format!("error: no session with pid {pid}\n"),
    }
}

pub fn task_command_of<'a>(history: &'a History, id: &str) -> Option<&'a str> {
    history
        .agents
        .iter()
        .flat_map(|agent| {
            std::iter::once(&agent.spans).chain(agent.previous.iter().map(|(_, spans)| spans))
        })
        .flat_map(|spans| spans.tasks.tasks())
        .filter(|task| task_id(&task.id) == id)
        .find_map(|task| task.command.as_deref())
}

pub async fn set_role(queries: &mpsc::Sender<Query>, argument: &str) -> String {
    let words: Vec<&str> = argument.split_whitespace().collect();
    let [id, role @ ("service" | "work")] = words.as_slice() else {
        return "error: usage: task ID service|work\n".into();
    };
    let (reply, response) = oneshot::channel();
    let window = Window {
        day: String::new(),
        start: 0,
        end: i64::MAX,
    };
    if queries.send(Query::new(window, reply)).await.is_err() {
        return "error: store unavailable\n".into();
    }
    let Ok(history) = response.await else {
        return "error: store unavailable\n".into();
    };
    let Some(command) = task_command_of(&history, id) else {
        return format!("error: no task {id} with a command\n");
    };
    let Some(pattern) = crate::model::commands::pattern(command) else {
        return format!("error: no command prefix to match in task {id}\n");
    };
    let key = if *role == "service" { "server" } else { "work" };
    match crate::config::set_pattern(key, &pattern) {
        Ok(path) => format!(
            "{key} {pattern} written to {}; restart the daemon to apply it\n",
            path.display()
        ),
        Err(error) => format!("error: {error}\n"),
    }
}
