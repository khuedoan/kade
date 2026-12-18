//! A viewer can claim size independently or ask the host to follow input focus.

use super::{Frame, Pane, Viewer};
use kade_protocol::terminal::{Claim, ControlState, SIZE_STATE};
use kade_session::ownership::{self, Ownership, SizeClaim};
use kade_session::terminal::Grid;
use std::sync::Arc;

pub(super) enum Policy {
    Passive,
    Fit(Option<SizeClaim>),
    Explicit {
        claimed: bool,
        reported: Option<ControlState>,
    },
}

impl Viewer {
    pub(super) fn claim_size(&mut self, sizes: &mut Ownership, action: Claim) {
        self.sizing = Policy::Explicit {
            claimed: action != Claim::Release,
            reported: None,
        };
        let mode = match action {
            Claim::Request => SizeClaim::Request,
            Claim::Take => SizeClaim::Take,
            Claim::Release => return sizes.release(self.id),
        };
        sizes.claim(ownership::Claim { id: self.id, mode });
    }

    pub(super) fn fit(&mut self, sizes: &mut Ownership) {
        if !matches!(self.sizing, Policy::Fit(_)) {
            sizes.release(self.id);
            self.sizing = Policy::Fit(None);
        }
    }

    pub(super) fn report_size(&mut self, holder: Option<u64>) {
        let Policy::Explicit { claimed, reported } = &mut self.sizing else {
            return;
        };
        let next = if holder == Some(self.id) {
            ControlState::Controlling
        } else if *claimed {
            ControlState::Waiting
        } else {
            ControlState::Watching
        };
        if *reported != Some(next)
            && self
                .output
                .try_send(Frame::new(SIZE_STATE, Arc::<[u8]>::from([next as u8])))
                .is_ok()
        {
            *reported = Some(next);
        }
    }
}

impl Pane {
    pub(super) fn requested_size(&mut self) -> Option<Grid> {
        let viewers = &mut self.block.viewers;
        let sizes = &mut self.sizing;
        while let Some(stale) = sizes
            .entries()
            .iter()
            .find(|claim| !viewers.iter().any(|v| v.id == claim.id))
        {
            sizes.release(stale.id);
        }

        let active = self.control.current(viewers).map(|viewer| viewer.id);
        let independent = viewers
            .iter()
            .any(|v| Some(v.id) == sizes.holder() && matches!(v.sizing, Policy::Explicit { .. }));
        for viewer in viewers.iter_mut() {
            let Policy::Fit(previous) = &mut viewer.sizing else {
                continue;
            };
            let desired = if !viewer.can_resize {
                None
            } else if active == Some(viewer.id) && !independent {
                Some(SizeClaim::Take)
            } else if (active.is_none() && viewer.control.is_none() && !viewer.plain)
                || active == Some(viewer.id)
            {
                Some(SizeClaim::Request)
            } else {
                None
            };
            if *previous != desired {
                *previous = desired;
                if let Some(mode) = desired {
                    sizes.claim(ownership::Claim {
                        id: viewer.id,
                        mode,
                    });
                } else {
                    sizes.release(viewer.id);
                }
            }
        }
        let id = sizes.holder()?;
        let owner = viewers.iter().find(|viewer| viewer.id == id)?;
        self.block.grid.resize(owner.size?, owner.can_resize)
    }
}
