//! Report the child status independently of draining or dismissing its screen.

use super::{CaptureRange, Error, Pane, ProcessEvent, ProgramControls, TerminalProcess};
use kade_protocol::api::block::CaptureFormat;
use kade_protocol::terminal::{KeyAction, KeyEvent};
use kade_terminal::ExportError;
use std::ops::ControlFlow;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

pub(super) fn dismiss_key(key: &KeyEvent) -> bool {
    key.key == "enter"
        && key.modifiers == 0
        && matches!(key.action, KeyAction::Press | KeyAction::Repeat)
}

pub(super) const fn dismisses_held_job(bytes: &[u8]) -> bool {
    matches!(bytes, b"\r" | b"\n" | b"\r\n")
}

#[derive(Clone, Copy)]
pub(crate) enum Job {
    Foreground,
    Detached,
    KeepOpen,
}

impl Job {
    pub(super) fn hold(self, code: u32, elapsed: Duration) -> bool {
        match self {
            Self::Foreground => code != 0 && elapsed < Duration::from_millis(250),
            Self::Detached => false,
            Self::KeepOpen => true,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Exit {
    pub(super) code: u32,
    pub(super) writers_remain: bool,
    pub(super) elapsed: Duration,
}

#[derive(Default)]
pub(crate) struct ExitStatus {
    code: Mutex<Option<u32>>,
    changed: Condvar,
}

impl ExitStatus {
    pub(crate) fn wait(&self, timeout: Duration) -> Option<u32> {
        let code = self.code.lock().expect("terminal exit code");
        let (code, _) = self
            .changed
            .wait_timeout_while(code, timeout, |value| value.is_none())
            .expect("terminal exit code");
        *code
    }

    pub(super) fn report(&self, code: u32, report: &impl Fn(ProcessEvent<'_>)) {
        let mut current = self.code.lock().expect("terminal exit code");
        if current.is_some() {
            return;
        }
        *current = Some(code);
        drop(current);
        self.changed.notify_all();
        report(ProcessEvent::Exited(code));
    }
}

pub(crate) struct Finished {
    pub code: u32,
    capture: Option<Result<Vec<u8>, ExportError>>,
    keeps_pane: bool,
}

impl Finished {
    pub(crate) const fn keeps_pane(&self) -> bool {
        self.keeps_pane
    }

    pub(crate) fn capture(
        &self,
        format: CaptureFormat,
        range: CaptureRange,
    ) -> super::Result<&[u8]> {
        if format != CaptureFormat::Text || range != CaptureRange::History {
            return Err(Error::FinishedFormat);
        }
        self.capture
            .as_ref()
            .ok_or(Error::NotRetained)?
            .as_deref()
            .map_err(|error| (*error).into())
    }
}

impl TerminalProcess {
    pub(crate) fn finished(&self) -> Option<Arc<Finished>> {
        self.finished.get().cloned()
    }

    pub(crate) fn exit_status(&self) -> Arc<ExitStatus> {
        Arc::clone(&self.exit)
    }
}

impl Pane {
    pub(super) fn complete_if_drained(
        &mut self,
        shell: &TerminalProcess,
        controls: &mut impl ProgramControls,
        report: &impl Fn(ProcessEvent<'_>),
    ) -> ControlFlow<()> {
        if let Some(&exit) = self.lifecycle.finished() {
            let keeps_pane = shell
                .job
                .is_some_and(|job| job.hold(exit.code, exit.elapsed));
            let result = Finished {
                code: exit.code,
                capture: shell.job.and_then(|_| self.block.finished_text()),
                keeps_pane,
            };
            assert!(
                shell.finished.set(Arc::new(result)).is_ok(),
                "terminal output drained twice"
            );
            shell.exit.report(exit.code, report);

            if !shell.stopping.load(Ordering::Relaxed) {
                controls.exit();
            }

            if !keeps_pane {
                return ControlFlow::Break(());
            }

            self.lifecycle.hold();
            self.pending_input = None;

            let message = format!(
                "\x1b[?2026l\x1b[0m\r\n[Kade: command exited with status {}. Press Enter to close.]\r\n",
                exit.code
            );
            self.display(message.as_bytes().into(), report);
        }

        ControlFlow::Continue(())
    }
}
