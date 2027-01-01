//! A host can reply to Undo before either the catalog or the terminal screen arrives.

use crate::components::feedback::ErrorDisplay;
use crate::hosts::HostViewId;
#[cfg(test)]
#[cfg(feature = "visual-tests")]
mod replies;

use super::MAX_LOCAL_TABS;
use crate::window::Desktop;
use crate::window::input::{PendingEvent, PendingInput};
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::terminal::Restore;
use kade_client::workspace::{Restored, UndoOffer};
use kade_client::{PaneId, Result};
use kade_protocol::{SessionId, WindowId};
use std::time::Instant;

pub(super) enum PendingUndo {
    Request {
        origin: Option<PaneId>,
        input: PendingInput,
    },
    Attaching {
        origin: Option<PaneId>,
        tab: WindowId,
        scope: Option<SessionId>,
        pane: PaneId,
        input: PendingInput,
    },
    Canceled,
}

#[derive(Clone)]
pub(crate) struct UndoNotice {
    pub(crate) owner: HostViewId,
    pub(crate) offer: UndoOffer,
    pub(crate) label: gpui::SharedString,
}

impl Desktop {
    pub(crate) fn undo_notice(&self, cx: &Context<Self>) -> Option<UndoNotice> {
        let (owner, offer) = self
            .host_views(cx)
            .filter_map(|(id, app)| Some((id, app.workspace.undo_offer()?)))
            .max_by_key(|(_, offer)| offer.received)?;
        let label = if owner == HostViewId::current(cx) {
            format!("Closed {}", offer.name)
        } else {
            format!("{} · Closed {}", self.host_label(owner, cx)?, offer.name)
        };
        Some(UndoNotice {
            owner,
            offer,
            label: label.into(),
        })
    }

    pub(crate) fn undo_finished(&mut self, result: Result<()>, cx: &mut Context<Self>) {
        match result {
            Ok(()) => {
                self.input.cancel_redirected_undo(&mut self.workspace);
                if matches!(self.workspace.undo, Some(PendingUndo::Request { .. })) {
                    self.finish_undo(cx);
                } else {
                    self.workspace.catalog.discard_restore();
                    self.workspace.undo = None;
                }
            }
            Err(error) => {
                self.workspace.undo = None;
                self.show_host_error(error.to_string(), ErrorDisplay::TabPicker, cx);
            }
        }
    }

    fn item_restored(&mut self, restored: Restored, input: PendingInput, cx: &mut Context<Self>) {
        let mut windows = restored.windows.into_iter();
        let Some((entry, pane)) = windows.next() else {
            if let Some(id) = restored.session {
                self.workspace.set_session_scope(&mut self.input, Some(id));
            }
            return;
        };

        let reserve = usize::from(self.workspace.tabs.position(entry.id).is_none());
        for (tab, previous) in windows {
            if self.workspace.tabs.len() + reserve >= MAX_LOCAL_TABS {
                self.feedback
                    .show("Tabs restored on the host. This window is full.", cx);
                break;
            }
            self.load_shared_tab(tab, previous);
        }

        let scope = restored
            .session
            .or_else(|| self.workspace.preferences.session_scope.and(entry.session));
        let tab = entry.id;
        let Some(index) = self.load_shared_tab(entry, pane) else {
            self.feedback
                .show("Tab restored on the host. This window is full.", cx);
            return;
        };

        let restored = &self.workspace.tabs[index].layout;
        let Some(focused) = restored.focused().filter(|id| {
            self.workspace.blocks.terminals.get(id).is_some_and(|p| {
                pane.is_none_or(|block| p.process.is_some_and(|process| process.block == block))
            })
        }) else {
            self.feedback
                .show("The original pane closed. Pending input discarded.", cx);
            return;
        };

        for id in restored.pane_ids() {
            self.workspace.wake_pane(&self.settings, id);
        }
        self.workspace.undo = Some(PendingUndo::Attaching {
            origin: self.workspace.layout().focused(),
            tab,
            scope,
            pane: focused,
            input,
        });
    }

    pub(crate) fn finish_undo(&mut self, cx: &mut Context<Self>) {
        if let Some(restored) = self.workspace.catalog.take_restored() {
            self.input.cancel_redirected_undo(&mut self.workspace);
            if let Some(PendingUndo::Request { input, .. }) = self.workspace.undo.take() {
                match restored {
                    Ok(item) => self.item_restored(item, input, cx),
                    Err(error) => self.show_host_error(error.to_string(), ErrorDisplay::Notice, cx),
                }
            }
        }

        let Some(PendingUndo::Attaching {
            origin,
            tab,
            scope,
            pane,
            ..
        }) = &self.workspace.undo
        else {
            return;
        };

        let Some(index) = self.workspace.tabs.position(*tab) else {
            self.workspace.undo = None;
            return;
        };

        let layout = &self.workspace.tabs[index].layout;
        let same_target =
            self.workspace.layout().focused() == *origin && layout.focused() == Some(*pane);
        let process = self
            .workspace
            .blocks
            .terminals
            .get(pane)
            .and_then(|p| p.process);
        let screens = layout
            .pane_ids()
            .into_iter()
            .map(|id| self.workspace.blocks.terminals.get(&id).map(|p| &p.status));

        match self
            .workspace
            .catalog
            .restore(*tab, *scope, process, same_target, screens)
        {
            Restore::Wait => return,
            Restore::Cancel => {
                self.workspace.undo = None;
                self.feedback
                    .show("Cannot show the restored tab. Pending input discarded.", cx);
                return;
            }
            Restore::Show => {}
        }

        let Some(PendingUndo::Attaching {
            scope, pane, input, ..
        }) = self.workspace.undo.take()
        else {
            unreachable!()
        };

        self.workspace.set_session_scope(&mut self.input, scope);
        self.show_tab(index, cx);
        self.publish_selection();
        self.workspace.save();

        if self.accepts_composition(pane) && self.machines.is_visible_host(cx) {
            self.replay_input(input, None, cx);
        }
    }
}

impl WorkspaceView {
    pub(crate) const fn undo_blocks_script_prompt(&self) -> bool {
        self.undo.is_some()
    }

    pub(crate) const fn undo_holds_input(&self) -> bool {
        matches!(
            self.undo,
            Some(PendingUndo::Request { .. } | PendingUndo::Attaching { .. })
        )
    }

    pub(crate) fn undo_input_redirected(&self) -> bool {
        matches!(
            self.undo,
            Some(PendingUndo::Request { origin, .. } | PendingUndo::Attaching { origin, .. })
                if self.layout().focused() != origin
        )
    }

    pub(crate) fn queue_undo_input(
        &mut self,
        event: impl FnOnce() -> PendingEvent,
    ) -> Option<Result<(), ()>> {
        match &mut self.undo {
            Some(PendingUndo::Request { input, .. } | PendingUndo::Attaching { input, .. }) => {
                Some(input.push(event))
            }
            _ => None,
        }
    }

    pub(crate) fn undo_offer(&self) -> Option<UndoOffer> {
        if self.undo.is_some() {
            return None;
        }
        self.catalog.undo_offer(Instant::now())
    }

    /// The host can move focus to the restored pane. Deliver the held input there.
    pub(crate) fn undo_follows_focus(&mut self) -> bool {
        let focus = self.layout().focused();
        let restored = focus
            .and_then(|id| self.blocks.terminals.get(&id))
            .and_then(|pane| pane.process)
            .is_some_and(|process| self.catalog.restores(process.block));
        if restored && let Some(PendingUndo::Request { origin, .. }) = &mut self.undo {
            *origin = focus;
            return true;
        }
        false
    }

    pub(crate) fn cancel_undo(&mut self) {
        if self.catalog.discard_restore() {
            self.undo = None;
            return;
        }
        self.undo = match self.undo.take() {
            Some(PendingUndo::Request { .. } | PendingUndo::Canceled) => {
                Some(PendingUndo::Canceled)
            }
            Some(PendingUndo::Attaching { .. }) | None => None,
        };
    }

    pub(crate) fn undo_close(&mut self, offer: &UndoOffer) -> bool {
        if self.undo.is_some() {
            return false;
        }
        let Some(work) = self.catalog.undo_work(&self.host, offer, Instant::now()) else {
            return false;
        };
        self.start(work);
        self.undo = Some(PendingUndo::Request {
            origin: self.layout().focused(),
            input: PendingInput::default(),
        });
        true
    }
}
