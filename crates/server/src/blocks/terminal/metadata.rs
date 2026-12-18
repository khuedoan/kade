//! State that survives the last screen viewer.

use super::{ProcessEvent, TerminalProcess};
use crate::ports;
use crate::programs::Process;
use kade_protocol::ProcessRef;
use kade_protocol::api::activity::{ForegroundProcess, TerminalMetadata, TerminalProgress};
use kade_protocol::terminal::{ProgramStatus, display_title};
use kade_terminal::Directory;
#[cfg(test)]
use std::io;
use std::num::NonZeroU16;
use std::sync::{Arc, MutexGuard};
use std::time::Instant;

#[derive(Default, PartialEq, Eq)]
struct Sample {
    foreground: Option<ForegroundProcess>,
    ports: Vec<NonZeroU16>,
}

#[derive(Default)]
pub(super) struct Metadata {
    sample: Sample,
    sampled: Option<Instant>,
    title: Option<String>,
    directory: Option<Directory>,
    exit_code: Option<u32>,
    program: Option<Arc<ProgramStatus>>,
    progress: Option<TerminalProgress>,
}

fn replace<T: PartialEq>(item: &mut T, value: T) -> bool {
    if *item == value {
        return false;
    }
    *item = value;
    true
}

impl TerminalProcess {
    fn metadata(&self) -> MutexGuard<'_, Metadata> {
        self.metadata.lock().expect("terminal metadata")
    }

    pub(crate) fn sample(&self) -> bool {
        let started = Instant::now();
        if !self.owns_child() {
            return false;
        }
        let foreground = Process::foreground_process(self.pid);
        let mut ports: Vec<_> = ports::list(self)
            .into_iter()
            .map(|item| item.port)
            .collect();
        ports.dedup();
        self.publish_sample(started, Sample { foreground, ports })
    }

    fn publish_sample(&self, started: Instant, sample: Sample) -> bool {
        let mut current = self.metadata();
        if current.exit_code.is_some()
            || !self.owns_child()
            || current.sampled.is_some_and(|last| last >= started)
        {
            return false;
        }
        current.sampled = Some(started);
        replace(&mut current.sample, sample)
    }

    pub(crate) fn presentation(
        &self,
        address: ProcessRef,
        host: Option<&str>,
    ) -> (Option<Arc<ProgramStatus>>, TerminalMetadata) {
        let current = self.metadata();
        let directory = current
            .directory
            .as_ref()
            .and_then(|path| path.for_host(host));
        let program = current.program.as_deref();
        let progress = current
            .progress
            .or_else(|| program?.progress().map(TerminalProgress::Running));
        let metadata = TerminalMetadata {
            address,
            title: current.title.clone(),
            directory: directory.map(str::to_owned),
            foreground: current.sample.foreground.clone(),
            ports: current.sample.ports.clone(),
            program: program.and_then(ProgramStatus::program_name),
            status: program.and_then(ProgramStatus::reported_activity),
            progress: current.exit_code.is_none().then_some(progress).flatten(),
            exit_code: current.exit_code,
        };

        (current.program.clone(), metadata)
    }

    pub(super) fn observe(&self, event: ProcessEvent<'_>) -> bool {
        match event {
            ProcessEvent::Title(value) => replace(&mut self.metadata().title, display_title(value)),
            ProcessEvent::Pwd(value) => {
                replace(&mut self.metadata().directory, Directory::parse(value))
            }
            ProcessEvent::Progress(value) => replace(&mut self.metadata().progress, value),
            ProcessEvent::Exited(code) => {
                let mut current = self.metadata();
                current.sample = Sample::default();
                current.progress = None;
                replace(&mut current.exit_code, Some(code))
            }
            _ => false,
        }
    }

    pub(super) fn update_program(&self, bytes: &[u8], report: &impl Fn(ProcessEvent<'_>)) {
        let program = serde_json::from_slice::<ProgramStatus>(bytes)
            .ok()
            .filter(|program| program.reported_activity().is_some())
            .map(Arc::new);

        self.metadata().program = program;
        report(ProcessEvent::Status);
    }
}

#[cfg(test)]
#[test]
fn a_sample_cannot_replace_newer_data_or_outlive_its_child() -> io::Result<()> {
    use super::Inbox;
    use kade_session::terminal::Grid;
    use std::os::unix::net::UnixStream;
    use std::process::Command;
    use std::time::Duration;

    let (inbox, _) = Inbox::new();
    let (wake, _) = UnixStream::pair()?;
    let mut child = Command::new("/bin/sh").args(["-c", "exit 0"]).spawn()?;
    let mut terminal =
        TerminalProcess::new(inbox.requests(), child.id(), Grid::INITIAL, None, wake);
    let observed = Instant::now();
    let port = NonZeroU16::MIN;
    let sample = Sample {
        foreground: None,
        ports: vec![port],
    };
    let initial = terminal.publish_sample(observed, sample);
    let duplicate = terminal.publish_sample(observed, Sample::default());
    let next = observed + Duration::from_secs(1);
    terminal.child.get_mut().expect("PTY child mutex").take();
    child.wait()?;
    assert!(initial);
    assert!(!duplicate);
    assert!(!terminal.publish_sample(next, Sample::default()));
    assert_eq!(terminal.metadata().sample.ports, [port]);
    Ok(())
}
