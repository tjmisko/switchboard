use crate::process::Process;
use crate::process::ProcessKey;

#[derive(Debug)]
pub enum Event {
    ProcessDetect(Process),
    ProcessDeath(ProcessKey),
    WindowManagerEvent,
    HookEvent,
}
