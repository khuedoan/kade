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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_progress_survives_a_full_keyboard_queue() {
        use crate::terminal::viewer::{self, INPUT_CAPACITY};
        use std::mem;

        let (mut input, driver) = viewer::channel(crate::test_pane(1));
        for _ in 0..INPUT_CAPACITY {
            input.try_send(Input::UserBytes(vec![b'a'])).unwrap();
        }
        input.apply(1, Event::Resumed, |_| Ok::<_, ()>(())).unwrap();
        for _ in 0..2 * REPORT_INTERVAL {
            input
                .apply(1, Event::Released, |_| Ok::<_, ()>(()))
                .unwrap();
        }
        let viewport = mem::take(&mut driver.pane.pending.lock().unwrap().viewport);
        let mut delivered = Vec::new();
        driver
            .inputs
            .messages
            .try_recv()
            .unwrap()
            .deliver(1, viewport, |message| {
                delivered.push(message);
                Ok(())
            })
            .unwrap();
        assert!(
            matches!(delivered.as_slice(), [Input::Progress(count), Input::UserBytes(_)] if *count == 2 * REPORT_INTERVAL)
        );
    }

    #[test]
    fn failed_render_cannot_open_input_or_advance_the_screen() {
        use crate::terminal::viewer;
        let (mut input, driver) = viewer::channel(crate::test_pane(1));
        let failed = input.apply(
            1,
            Event::Snapshot(SnapshotMarker::ReplayReady, vec![]),
            |_| Err::<(), _>("decode"),
        );
        assert!(matches!(failed, Err(ApplyError::Render("decode"))));
        assert_eq!(input.view.applied, None);
        assert!(driver.inputs.ready.try_recv().is_err());
        assert!(driver.inputs.messages.try_recv().is_err());

        input.apply(1, Event::Resumed, |_| Ok::<_, ()>(())).unwrap();
        assert_eq!(driver.inputs.ready.try_recv(), Ok(()));
        let failed = input.apply(1, Event::Output(vec![42]), |_| Err::<(), _>("lost"));
        assert!(failed.is_err());
        assert_eq!(input.view.applied, Some(0));
    }

    #[test]
    fn report_only_live_updates_from_this_screen() {
        let mut view = TerminalView::default();
        assert_eq!(view.applied(&Event::Replay(vec![1])), None);
        for start in [
            Event::Snapshot(SnapshotMarker::Screen, vec![]),
            Event::Resumed,
            Event::Snapshot(SnapshotMarker::ReplayReady, vec![]),
        ] {
            assert_eq!(view.applied(&start), Some(Report::Ready));
            assert_eq!(
                view.applied(&Event::Snapshot(SnapshotMarker::History, vec![])),
                None
            );
            for _ in 1..REPORT_INTERVAL {
                assert_eq!(view.applied(&Event::Output(vec![1])), None);
            }
            assert_eq!(
                view.applied(&Event::Released),
                Some(Report::Advance(REPORT_INTERVAL))
            );
            assert_eq!(view.applied(&Event::Reset), None);
            assert_eq!(view.applied(&Event::Released), None);
        }
    }
}
