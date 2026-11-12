use crate::Process;

/// Agent: one running instance of a harness.
#[derive(Debug, Clone)]
pub struct Agent {
    pub title: String,
    pub project: String,
    pub process: Process,
    pub location: Option<crate::location::Location>,
    pub observed_at: i64,
    pub ended_at: Option<i64>,
    pub session: Option<String>,
    pub spans: crate::spans::Spans,
    pub previous: Vec<(String, crate::spans::Spans)>,
    pub session_started_at: i64,
    pub session_bound_at: i64,
}

impl Agent {
    pub fn new(process: Process, at: i64) -> Self {
        Self {
            title: process.harness.name().to_string(),
            project: process
                .cwd
                .as_deref()
                .and_then(crate::names::lookup)
                .and_then(|name| name.short)
                .or_else(|| {
                    process
                        .cwd
                        .as_ref()
                        .and_then(|p| p.file_name())
                        .map(|p| p.to_string_lossy().into_owned())
                })
                .unwrap_or_default(),
            location: (process.tty != 0).then_some(crate::location::Location::Tty(process.tty)),
            process,
            observed_at: at,
            ended_at: None,
            session: None,
            spans: Default::default(),
            previous: Vec::new(),
            session_started_at: at,
            session_bound_at: at,
        }
    }

    pub fn process(&self) -> &Process {
        &self.process
    }
}
