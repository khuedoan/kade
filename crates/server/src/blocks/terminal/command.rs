//! Workspace commands run on the same queue as viewer input.

use super::{CaptureRange, Error, Pane, Request, Result, TerminalProcess};
use kade_protocol::api::block::CaptureFormat;
use kade_protocol::api::window::SplitAxis;
use kade_protocol::terminal::{KeyEvent, PaneControlStatus};
use std::ops::ControlFlow;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, SyncSender};

pub(super) enum Command {
    Capture(CaptureFormat, CaptureRange, SyncSender<Result<Vec<u8>>>),
    Send(CommandInput, SyncSender<Result<()>>),
}

pub(super) enum CommandInput {
    Bytes(Vec<u8>),
    Key(KeyEvent),
}

impl TerminalProcess {
    pub(crate) const fn is_interactive(&self) -> bool {
        self.job.is_none()
    }

    pub(crate) fn best_fit_axis(&self) -> SplitAxis {
        if self.wide.load(Ordering::Relaxed) {
            SplitAxis::Horizontal
        } else {
            SplitAxis::Vertical
        }
    }

    pub(crate) fn attachments(&self) -> usize {
        self.attachments.load(Ordering::Relaxed)
    }

    pub(crate) fn send(&self, bytes: Vec<u8>) -> Result<()> {
        self.send_command(CommandInput::Bytes(bytes))
    }

    pub(crate) fn send_key(&self, input: KeyEvent) -> Result<()> {
        self.send_command(CommandInput::Key(input))
    }

    pub(crate) fn control_status(&self) -> Result<PaneControlStatus> {
        self.requests.call(Request::ControlStatus)
    }

    fn send_command(&self, input: CommandInput) -> Result<()> {
        self.requests
            .call(|reply| Request::Command(Command::Send(input, reply)))?
    }

    pub(crate) fn capture(&self, format: CaptureFormat, range: CaptureRange) -> Result<Vec<u8>> {
        if format == CaptureFormat::Text
            && range == CaptureRange::History
            && let Some(job) = self.finished()
        {
            return Ok(job.capture(format, range)?.to_vec());
        }

        if let Ok(result) = self
            .requests
            .call(|reply| Request::Command(Command::Capture(format, range, reply)))
        {
            return result;
        }

        Ok(self
            .finished()
            .ok_or(Error::Ended)?
            .capture(format, range)?
            .to_vec())
    }
}

impl Pane {
    pub(super) fn command(&self, command: Command) -> ControlFlow<()> {
        match command {
            Command::Send(_, reply) if self.block.hidden => {
                super::respond(&reply, Err(Error::Closed));
            }
            Command::Capture(format, range, reply) => {
                super::respond(&reply, self.block.capture(format, range));
            }
            Command::Send(command, reply) if self.lifecycle.held() => {
                let enter = match command {
                    CommandInput::Bytes(bytes) => super::completion::dismisses_held_job(&bytes),
                    CommandInput::Key(key) => super::completion::dismiss_key(&key),
                };
                if enter {
                    super::respond(&reply, Ok(()));
                    return ControlFlow::Break(());
                }

                super::respond(&reply, Err(Error::Ended));
            }
            Command::Send(command, reply) => {
                super::respond(&reply, self.enqueue_command(command));
            }
        }

        ControlFlow::Continue(())
    }

    fn enqueue_command(&self, command: CommandInput) -> Result<()> {
        if !self.lifecycle.accepts_changes() {
            return Err(Error::Ended);
        }
        if self.pending_input.is_some() {
            return Err(Error::QueueFull);
        }

        let bytes = match command {
            CommandInput::Bytes(bytes) => bytes,
            CommandInput::Key(key) => self
                .block
                .engine()
                .ok_or(Error::Keyboard)?
                .encode_key(&key)?,
        };
        if bytes.is_empty() {
            return Ok(());
        }

        self.writer.command(bytes).map_err(|error| match error {
            mpsc::TrySendError::Full(_) => Error::QueueFull,
            mpsc::TrySendError::Disconnected(_) => Error::Ended,
        })
    }
}
