//! Identify programs and record verified restart commands on Unix.

mod agent;
mod error;
mod process;
mod resume;
mod rules;
mod target;

use crate::blocks::terminal::ProgramControls;
pub use agent::{AgentInvocation, AgentLaunch, HookAgent};
pub use error::Error;
pub(crate) use error::Result;
pub use process::Process;
pub(crate) use resume::{Restart, Resume};
pub use resume::{RestartReport, write_restart_report};
pub(crate) use rules::{DetectedProgram, RestartRules};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

pub(crate) struct Controls {
    resume: Option<Resume>,
    stopping: Arc<AtomicBool>,
    warned: bool,
}

impl Controls {
    pub(crate) const fn new(resume: Option<Resume>, stopping: Arc<AtomicBool>) -> Self {
        Self {
            resume,
            stopping,
            warned: false,
        }
    }

    fn update_resume(&mut self, update: impl FnOnce(&mut Resume) -> Result<()>) {
        if !self.stopping.load(Ordering::Relaxed)
            && let Some(resume) = &mut self.resume
            && update(resume).is_err()
            && !self.warned
        {
            self.warned = true;
            tracing::warn!(event = "restart_record_failed", block = %resume.block, "Cannot update the restart record");
        }
    }
}

impl ProgramControls for Controls {
    fn restart(&mut self, bytes: &[u8], pid: u32) {
        self.update_resume(|resume| resume.report(bytes, pid));
    }

    fn tick(&mut self, pid: u32) {
        self.update_resume(|resume| resume.reap(pid));
    }

    fn exit(&mut self) {
        self.update_resume(Resume::exit);
    }
}
