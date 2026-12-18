//! Reserve a request while its terminal or service is acquired outside the writer.

use super::{Committed, Edit, Sessions, Workspace, WriterState};
use crate::admission::Caller;
use crate::session::launch::{LaunchClaim, RunReceipt};
use crate::session::receipts::{Attempt, Receipts};
use crate::session::service::ServiceReceipt;
use crate::{Error, Result};
use kade_protocol::api::block::MAX_SERVICES;
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::api::session::SessionCreateReceipt;
use kade_protocol::api::window::WindowBuildReceipt;
use kade_protocol::{RequestId, SessionId};
use serde::Serialize;
use std::collections::HashMap;
use std::convert::Infallible;
use std::hash::Hash;
use std::num::NonZeroU16;
use std::sync::Arc;

pub(in crate::session) trait StartReceipt: Clone {
    type Id: Copy + Eq + Hash;
    type Resource;

    fn history(writer: &mut WriterState) -> &mut Starts<Self>;
}

impl StartReceipt for PlacementReceipt {
    type Id = RequestId;
    type Resource = LaunchClaim;

    fn history(writer: &mut WriterState) -> &mut Starts<Self> {
        &mut writer.placements
    }
}

impl StartReceipt for RunReceipt {
    type Id = RequestId;
    type Resource = LaunchClaim;

    fn history(writer: &mut WriterState) -> &mut Starts<Self> {
        &mut writer.runs
    }
}

impl StartReceipt for SessionCreateReceipt {
    type Id = SessionId;
    type Resource = Vec<LaunchClaim>;

    fn history(writer: &mut WriterState) -> &mut Starts<Self> {
        &mut writer.creations
    }
}

impl StartReceipt for WindowBuildReceipt {
    type Id = RequestId;
    type Resource = Vec<LaunchClaim>;

    fn history(writer: &mut WriterState) -> &mut Starts<Self> {
        &mut writer.builds
    }
}

impl StartReceipt for ServiceReceipt {
    type Id = RequestId;
    type Resource = Option<SessionId>;

    fn history(writer: &mut WriterState) -> &mut Starts<Self> {
        &mut writer.services
    }
}

type Key<R> = (Caller, <R as StartReceipt>::Id);

pub(in crate::session) struct Claim<R: StartReceipt> {
    key: Key<R>,
    arguments: Vec<u8>,
}

impl<R: StartReceipt> Claim<R> {
    pub(in crate::session) fn try_new(
        caller: Caller,
        id: R::Id,
        arguments: impl Serialize,
    ) -> Result<Self> {
        Ok(Self {
            key: (caller, id),
            arguments: serde_json::to_vec(&arguments)?,
        })
    }
}

#[derive(Clone, Copy)]
enum Busy {
    Wait,
    Conflict(Option<SessionId>),
}

pub(in crate::session) enum Start<'a, R: StartReceipt, Plan> {
    New(Reservation<'a, R>, Plan),
    Done(R),
}

pub(in crate::session) struct Reservation<'a, R: StartReceipt> {
    sessions: &'a Sessions,
    key: Option<Key<R>>,
}

pub(in crate::session) struct Starts<R: StartReceipt> {
    pending: HashMap<Key<R>, Pending<R>>,
    received: Receipts<R, R::Id>,
}

struct Pending<R: StartReceipt> {
    attempt: Attempt<R::Id>,
    resource: R::Resource,
    _done: flume::Sender<Infallible>,
    wait: flume::Receiver<Infallible>,
}

impl<R: StartReceipt> Default for Starts<R> {
    fn default() -> Self {
        Self {
            pending: HashMap::new(),
            received: Receipts::default(),
        }
    }
}

impl<R: StartReceipt> Starts<R> {
    pub(in crate::session) fn claims(&self) -> impl ExactSizeIterator<Item = &R::Resource> {
        self.pending.values().map(|pending| &pending.resource)
    }

    fn waiting(&self, key: &Key<R>) -> Option<flume::Receiver<Infallible>> {
        self.pending.get(key).map(|pending| pending.wait.clone())
    }
}

impl Starts<SessionCreateReceipt> {
    pub(in crate::session) fn reserves_session(&self, id: SessionId) -> bool {
        self.pending.keys().any(|(_, pending)| *pending == id)
    }
}

impl Sessions {
    pub(in crate::session) fn reserve_launch<R: StartReceipt, Plan>(
        &self,
        claim: &Claim<R>,
        prepare: impl FnOnce(&Workspace, &WriterState) -> Result<(R::Resource, Plan)>,
    ) -> Result<Start<'_, R, Plan>> {
        self.reserve(claim, Busy::Wait, prepare)
    }

    pub(in crate::session) fn reserve_service(
        &self,
        claim: &Claim<ServiceReceipt>,
        owner: Option<SessionId>,
        requested_port: Option<NonZeroU16>,
    ) -> Result<Start<'_, ServiceReceipt, ()>> {
        self.reserve(claim, Busy::Conflict(owner), |state, writer| {
            if state.blocks.services().count() + writer.services.claims().len() >= MAX_SERVICES {
                return Err(Error::Limit("Service block"));
            }
            state.check_listener_port(requested_port)?;
            Ok((owner, ()))
        })
    }

    fn reserve<R: StartReceipt, Plan>(
        &self,
        claim: &Claim<R>,
        busy: Busy,
        prepare: impl FnOnce(&Workspace, &WriterState) -> Result<(R::Resource, Plan)>,
    ) -> Result<Start<'_, R, Plan>> {
        loop {
            let mut writer = self.writer();
            self.check_running()?;
            let starts = R::history(&mut writer);
            let (caller, id) = claim.key;
            let attempt = starts
                .received
                .encoded_attempt(caller, id, &claim.arguments);
            if let Some(value) = starts.received.lookup(&attempt)? {
                return Ok(Start::Done(value));
            }

            let state = self.read();
            if let Busy::Conflict(session) = busy {
                state.check_session(session)?;
            }

            if let Some(pending) = starts.pending.get(&claim.key) {
                if matches!(busy, Busy::Conflict(_)) {
                    return Err(Error::Conflict("Service acquisition is in progress"));
                }
                if pending.attempt != attempt {
                    return Err(Error::RequestConflict);
                }
                let done = pending.wait.clone();
                drop(writer);
                let _closed = done.recv();
                continue;
            }

            let (resource, value) = prepare(&state, &writer)?;
            let (done, wait) = flume::bounded(0);
            R::history(&mut writer).pending.insert(
                claim.key,
                Pending {
                    attempt,
                    resource,
                    _done: done,
                    wait,
                },
            );
            return Ok(Start::New(
                Reservation {
                    sessions: self,
                    key: Some(claim.key),
                },
                value,
            ));
        }
    }

    pub(in crate::session) fn launch_receipt(
        &self,
        caller: Caller,
        id: RequestId,
    ) -> Result<(Arc<Workspace>, PlacementReceipt)> {
        loop {
            let mut writer = self.writer();
            let starts = &mut writer.placements;
            if let Some(done) = starts.waiting(&(caller, id)) {
                drop(writer);
                let _closed = done.recv();
                continue;
            }
            let receipt = starts
                .received
                .resolve(caller, id)
                .ok_or(Error::Missing("launch"))?;
            return Ok((self.read(), receipt.clone()));
        }
    }
}

impl<R: StartReceipt> Reservation<'_, R> {
    pub(in crate::session) fn complete<T>(
        mut self,
        change: impl FnOnce(&mut Edit) -> Result<T>,
        receipt: impl FnOnce(Committed<T>) -> R,
    ) -> Result<R> {
        let key = self.key.take().expect("active reservation");
        let mut writer = self.sessions.writer();
        let starts = R::history(&mut writer);
        let pending = starts.pending.remove(&key).expect("reserved start");
        let result = self.sessions.check_running().and_then(|()| {
            let mut edit = Edit::new(self.sessions.read());
            let result = change(&mut edit)?;
            self.sessions.commit(edit, result, |value| {
                let value = receipt(value);
                starts.received.commit(pending.attempt, &value);
                value
            })
        });
        drop(writer);
        drop(pending);
        result.map(super::Applied::finish)
    }
}

impl<R: StartReceipt> Drop for Reservation<'_, R> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            R::history(&mut self.sessions.writer()).pending.remove(&key);
        }
    }
}
