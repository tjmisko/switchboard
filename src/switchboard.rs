use crate::agents::Agent;
use crate::{Process, ProcessKey};

pub struct Switchboard {
    agents: Vec<Agent>,
}

impl Switchboard {
    pub fn new() -> Self {
        Self { agents: Vec::new() }
    }

    pub fn add(&mut self, process: Process) {
        self.agents.push(Agent::new(
            process.harness.process_name().to_string(),
            "Placeholder".to_string(),
            process,
        ));
    }

    pub fn remove(&mut self, p_key: ProcessKey) {
        self.agents.retain(|a| a.process().process_key() != p_key)
    }

    pub fn agents(&self) -> std::slice::Iter<'_, Agent> {
        self.agents.iter()
    }
}
