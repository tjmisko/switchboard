use crate::Process;

#[derive(Debug)]
pub struct Agent {
    title: String,
    project: String,
    process: Process,
}

impl Agent {
    pub fn new(title: String, project: String, process: Process) -> Self {
        Self {
            title,
            project,
            process,
        }
    }

    pub fn process(&self) -> &Process {
        &self.process
    }
}
