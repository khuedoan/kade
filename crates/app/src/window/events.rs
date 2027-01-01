use super::{Desktop, Status};
use crate::components::feedback::ErrorDisplay;
use crate::session::{Event, PaneEvent};
use gpui::Context;
use kade_client::PaneId;
use kade_client::workspace::Closed;
use kade_client::workspace::work::Finished;
#[cfg(all(test, feature = "visual-tests"))]
use std::sync::Arc;
use std::time::{Duration, Instant};

const EVENT_BATCH_PAUSE: Duration = Duration::from_millis(1);

fn event_budget(pause: Duration) -> Duration {
    (pause / 10).clamp(Duration::from_millis(2), Duration::from_millis(50))
}

impl Desktop {
    pub(crate) fn event_sender(cx: &Context<Self>) -> async_channel::Sender<Event> {
        const CAPACITY: usize = 12;

        let (tx, rx) = async_channel::bounded(CAPACITY);

        cx.spawn(async move |this, cx| {
            let mut pause = Duration::ZERO;
            while let Ok(event) = rx.recv().await {
                let budget = event_budget(pause);
                let batch = this.update(cx, |app, cx| {
                    let started = Instant::now();
                    app.update_event(event, cx);

                    for _ in 0..CAPACITY {
                        if started.elapsed() >= budget {
                            break;
                        }
                        let Ok(event) = rx.try_recv() else {
                            break;
                        };

                        app.update_event(event, cx);
                    }

                    cx.notify();
                });

                if batch.is_err() {
                    break;
                }

                pause = if rx.is_empty() {
                    Duration::ZERO
                } else {
                    let started = Instant::now();
                    cx.background_executor().timer(EVENT_BATCH_PAUSE).await;
                    started.elapsed()
                };
            }
        })
        .detach();

        tx
    }

    pub(crate) fn update_event(&mut self, event: Event, cx: &mut Context<Self>) {
        match event {
            #[cfg(all(test, feature = "visual-tests"))]
            Event::Catalog(snapshot) => self.apply_catalog(&Arc::new(snapshot.into()), cx),
            #[cfg(all(test, feature = "visual-tests"))]
            Event::CatalogUnavailable => self.disconnect_catalog(),
            Event::TabEdit(edit, reply) => {
                if let Some(Finished::Catalog(result)) = self.workspace.complete_host_work(reply) {
                    self.workspace
                        .finish_tab_edit(&mut self.feedback, &edit, result);
                }
            }
            Event::TabRevision(edit, version) => {
                self.workspace
                    .finish_tab_revision(&mut self.feedback, &edit, version);
            }
            Event::Mutation(reply) => {
                if let Some(result) = self.workspace.complete_host_work(reply) {
                    self.finish_mutation(result, cx);
                }
            }
            Event::Pane(viewer, event) => {
                if let Some(id) = viewer.active_pane() {
                    self.update_pane(id, event, cx);
                }
            }
            #[cfg(any(test, feature = "scene"))]
            event => {
                if let Some(result) = self.workspace.complete_scene_work(event) {
                    self.finish_mutation(result, cx);
                }
            }
        }
    }

    fn finish_mutation(&mut self, result: Finished, cx: &mut Context<Self>) {
        match result {
            Finished::Structure(result) => self.layout_edited(result, cx),
            Finished::Catalog(Err(error)) => {
                self.workspace.restore_host_tab_order();
                self.show_host_error(error.to_string(), ErrorDisplay::TabPicker, cx);
            }
            Finished::Catalog(Ok(())) | Finished::MoveReply(Ok(_)) => (),
            Finished::MoveReply(Err(error)) => {
                self.show_host_error(error.to_string(), ErrorDisplay::TabPicker, cx);
            }
            Finished::Renamed { result, next } => self.pane_renamed(result, next, cx),
            Finished::SessionSaved(result) => self.session_saved(result, cx),
            Finished::Closed(result) => self.close_finished(result, cx),
            Finished::Undone(result) => self.undo_finished(result, cx),
        }
    }

    fn close_finished(&mut self, result: kade_client::Result<Closed>, cx: &mut Context<Self>) {
        match result {
            Ok(closed) => Self::schedule_undo_expiry(closed.expires_in, cx),
            Err(error) => {
                self.workspace.interrupt_close_input(&mut self.input);
                let message = format!("Cannot close selection. {error}");
                self.show_host_error(message, ErrorDisplay::Notice, cx);
            }
        }
    }

    pub(crate) fn schedule_undo_expiry(expires_in: Option<Duration>, cx: &Context<Self>) {
        if let Some(delay) = expires_in {
            let timer = cx.background_executor().timer(delay);
            Self::on_ready(cx, timer, |_, (), cx| cx.notify()).detach();
        }
    }

    fn update_pane(&mut self, id: PaneId, event: PaneEvent, cx: &mut Context<Self>) {
        match event {
            PaneEvent::LaunchFailed(attempt) => self.launch_failed(id, attempt.as_ref(), cx),
            PaneEvent::Reconnecting => {
                self.workspace
                    .interrupt_pane(&mut self.input, id, Status::Connecting);
            }
            PaneEvent::Exited => {
                self.remove_exited_pane(id, cx);
                self.finish_undo(cx);
            }
            PaneEvent::Disconnected(address) => self.terminal_disconnected(id, address, cx),
            PaneEvent::Closed(error) => {
                self.workspace.interrupt_pane(
                    &mut self.input,
                    id,
                    Status::Closed(error.to_string()),
                );
                self.finish_undo(cx);
            }
            PaneEvent::Terminal { generation, event } => {
                self.apply_terminal(id, generation, event, cx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::event_budget;
    use std::num::ParseIntError;
    use std::time::Duration;

    #[test]
    fn lean_event_budgets() -> Result<(), ParseIntError> {
        for line in include_str!("../../tests/fixtures/event-budget.tsv").lines() {
            let (pause, expected) = line.split_once('\t').unwrap();
            let budget = event_budget(Duration::from_nanos(pause.parse()?));
            assert_eq!(budget, Duration::from_nanos(expected.parse()?), "{line}");
        }

        Ok(())
    }
}
