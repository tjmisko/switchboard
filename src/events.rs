use crate::process::Process;
use crate::process::ProcessKey;

#[derive(Debug)]
pub enum Event {
    ProcessStart(Process),
    ProcessDeath(ProcessKey),
    WindowManagerEvent,
    HookEvent,
}
