use crate::agents::Agent;
use crate::{Process, ProcessKey};
use crate::events::Event;

pub struct Switchboard {
    agents: Vec<Agent>,
}

impl Switchboard {
    pub fn apply(&mut self, event: Event) {
        match event {
            Event::ProcessDetect(process) => self.add(process),
            Event::ProcessDeath(key) => self.remove(key),
            _ => {}
        }
    }

    pub fn new() -> Self {
        Self { agents: Vec::new() }
    }

    fn add(&mut self, process: Process) {
        self.agents.push(Agent::new(
            process.harness.process_name().to_string(),
            "Placeholder".to_string(),
            process,
        ));
    }

    fn remove(&mut self, p_key: ProcessKey) {
        self.agents.retain(|a| a.process().process_key() != p_key)
    }

    pub fn agents(&self) -> std::slice::Iter<'_, Agent> {
        self.agents.iter()
    }
}
