use super::{Change, InputSender};
use crate::terminal::InputError;
use kade_protocol::terminal::{Event, Input, OUTPUT_WINDOW, SnapshotMarker};

const REPORT_INTERVAL: u64 = (OUTPUT_WINDOW / 4) as u64;

/// Application of a terminal record failed before the next input.
#[derive(Debug, thiserror::Error)]
pub enum ApplyError<E> {
    /// The renderer could not apply the event.
    #[error("Cannot apply terminal update: {0}")]
    Render(#[source] E),
    /// The connection changed while the renderer was applying the screen.
    #[error(transparent)]
    Input(#[from] InputError),
}

#[derive(Debug, PartialEq, Eq)]
enum Report {
    Ready,
    Advance(u64),
}

impl InputSender {
    /// Apply a terminal event before reporting progress or releasing typeahead.
    ///
    /// # Errors
    /// Returns the rendering error or a failure to acknowledge the active screen.
    pub fn apply<T, E>(
        &mut self,
        generation: u64,
        event: Event,
        render: impl FnOnce(Event) -> Result<T, E>,
    ) -> Result<T, ApplyError<E>> {
        let mut view = self.view;
        let report = view.applied(&event);
        let complete = matches!(
            event,
            Event::Snapshot(SnapshotMarker::End | SnapshotMarker::ReplayReady, _)
        );
        let result = render(event).map_err(ApplyError::Render)?;
        self.view = view;

        if let Some(report) = report {
            let applied = match report {
                Report::Ready => 0,
                Report::Advance(count) => count,
            };
            self.refresh(generation, Change::Progress(applied))?;
            if report == Report::Ready {
                self.screen_ready(generation)?;
            }
        }
        if complete {
            self.refresh(generation, Change::Applied)?;
        }
        Ok(result)
    }
}

/// Track what the user has seen independently of the reader's network cursor.
#[derive(Clone, Copy, Default)]
pub(super) struct TerminalView {
    applied: Option<u64>,
}

impl TerminalView {
    /// Return the next progress report. Send it only if the emulator applies the event.
    #[must_use]
    const fn applied(&mut self, event: &Event) -> Option<Report> {
        match event {
            Event::Reset => self.applied = None,
            Event::Resumed
            | Event::Snapshot(SnapshotMarker::Screen | SnapshotMarker::ReplayReady, _) => {
                self.applied = Some(0);
                return Some(Report::Ready);
            }
            Event::Output(_) | Event::Resized(_) | Event::Released => {
                if let Some(n) = &mut self.applied {
                    *n = n.saturating_add(1);
                    if n.is_multiple_of(REPORT_INTERVAL) {
                        return Some(Report::Advance(*n));
                    }
                }
            }
            _ => {}
        }
        None
    }

    /// Stamp the command before queuing it. Type-ahead belongs to the initial screen.
    #[must_use]
    pub(super) fn prepare(&self, mut input: Input) -> Input {
        if let Input::Intent(view) = &mut input {
            view.applied = self.applied.unwrap_or(0);
        }
        input
    }
}
