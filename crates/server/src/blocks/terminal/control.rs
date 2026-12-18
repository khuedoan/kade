//! Match streams to clients. `kade_session::terminal::Claims` decides who controls the pane.

use super::{ATTACHMENT_LIMIT, Viewer};
use kade_protocol::terminal::{Claim, ControlState, FocusMode, PaneControlStatus, PaneController};
use kade_session::terminal::{Claims, ClientKey};
use std::collections::{BTreeMap, VecDeque};

#[derive(Clone, Copy)]
pub(super) struct Binding {
    key: ClientKey,
    pub(super) reported: Option<ControlState>,
}

#[derive(Default)]
pub(super) struct Control {
    claims: Claims,
    live: Vec<u64>,

    latest: BTreeMap<u64, ClientKey>,
    first_claim_floor: u64,
}

impl Control {
    fn refresh(&mut self, viewers: &VecDeque<Viewer>) {
        self.live.clear();
        self.live.extend(viewers.iter().map(|viewer| viewer.id));
    }

    pub(super) fn current<'a>(&self, viewers: &'a VecDeque<Viewer>) -> Option<&'a Viewer> {
        self.claims.owner().map_or_else(
            || {
                viewers
                    .iter()
                    .rev()
                    .find(|viewer| viewer.focus == FocusMode::Active)
            },
            |owner| viewers.iter().find(|viewer| viewer.id == owner),
        )
    }

    pub(super) fn focus(&self, viewers: &mut VecDeque<Viewer>, index: usize) -> bool {
        if self.claims.owner().is_some() || viewers[index].control.is_some() {
            return false;
        }

        let mut viewer = viewers.remove(index).expect("known viewer");
        viewer.focus = FocusMode::Active;
        viewers.push_back(viewer);
        true
    }

    pub(super) fn controller(&self, viewers: &VecDeque<Viewer>) -> Option<PaneController> {
        self.current(viewers).map(|viewer| {
            let attachment = viewer.id;
            if self.claims.claimed() {
                PaneController::Explicit { attachment }
            } else {
                PaneController::Automatic { attachment }
            }
        })
    }

    pub(super) fn summary(&self, viewers: &VecDeque<Viewer>) -> PaneControlStatus {
        PaneControlStatus {
            controller: self.controller(viewers),
            waiting: self
                .claims
                .waiting()
                .iter()
                .map(|entry| entry.attachment)
                .filter(|id| viewers.iter().any(|viewer| viewer.id == *id))
                .collect(),
        }
    }

    fn bind(
        &mut self,
        viewers: &mut VecDeque<Viewer>,
        mut index: usize,
        key: ClientKey,
    ) -> Option<usize> {
        if let Some(bound) = viewers[index].control {
            return (bound.key == key).then_some(index);
        }

        let attachment = viewers[index].id;
        if attachment < self.first_claim_floor
            || self
                .latest
                .range(attachment..)
                .any(|(_, saved)| *saved == key)
        {
            viewers.remove(index);
            return None;
        }

        if let Some(previous) = viewers
            .iter()
            .position(|v| v.control.is_some_and(|b| b.key == key))
        {
            viewers.remove(previous);
            if previous < index {
                index -= 1;
            }
        }

        let oldest = viewers
            .iter()
            .filter(|v| v.control.is_none() && v.id != attachment)
            .map(|v| v.id)
            .min()
            .unwrap_or(u64::MAX);
        self.latest
            .retain(|id, saved| *id > oldest && *saved != key);
        if attachment > oldest {
            self.latest.insert(attachment, key);
        }

        if self.latest.len() > ATTACHMENT_LIMIT {
            self.first_claim_floor = self.latest.pop_first().expect("nonempty history").0;
        }

        Some(index)
    }

    pub(super) fn claim(
        &mut self,
        viewers: &mut VecDeque<Viewer>,
        index: usize,
        claim: Claim,
        key: ClientKey,
    ) {
        let Some(index) = self.bind(viewers, index, key) else {
            return;
        };

        let attachment = viewers[index].id;
        let active = self.current(viewers).map(|viewer| viewer.id);
        viewers[index].control = Some(Binding {
            key,
            reported: None,
        });
        viewers[index].focus = FocusMode::Watch;

        self.refresh(viewers);
        match claim {
            Claim::Take => self.claims.take(key, attachment, &self.live),
            Claim::Request => self.claims.request(key, attachment, active),
            Claim::Release => self.claims.release(key, attachment, &self.live),
        }
    }

    pub(super) fn reconcile(&mut self, viewers: &VecDeque<Viewer>) {
        self.refresh(viewers);
        self.claims.reconcile(&self.live);
        self.claims.trim(ATTACHMENT_LIMIT, &self.live);
    }

    pub(super) fn status(&self, viewer: u64, active: Option<u64>) -> ControlState {
        if active == Some(viewer) {
            ControlState::Controlling
        } else if self
            .claims
            .waiting()
            .iter()
            .any(|entry| entry.attachment == viewer)
        {
            ControlState::Waiting
        } else {
            ControlState::Watching
        }
    }
}
