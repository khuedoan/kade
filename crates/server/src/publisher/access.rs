use super::{Error, Result, store};
use kade_protocol::pairing::LIFETIME;
use kade_transport::iroh::EndpointId;
use kade_transport::policy::{DevicePolicy, Feature};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::BufReader;

use super::Publisher;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Instant;
use subtle::ConstantTimeEq as _;
use tokio::sync::{mpsc, watch};

pub use kade_transport::iroh::address::InvitationMode;

struct Request {
    peer: EndpointId,
    approval: watch::Sender<()>,
}

const MAX_REQUESTS: usize = 256;

type Requests = BTreeMap<String, Option<Request>>;

#[derive(Default)]
pub(super) struct Access {
    manual: HashSet<EndpointId>,

    paired: BTreeSet<EndpointId>,
    path: Option<PathBuf>,
    invitation: Option<Invitation>,
    pub(super) events: Option<mpsc::Sender<PairingEvent>>,
}

struct Invitation {
    token: [u8; 32],
    expires: Instant,
    phase: Phase,
}

enum Phase {
    Automatic(BTreeSet<EndpointId>),
    Pending(Requests),
    Verifying { code: String, request: Request },
}

#[derive(Clone, Copy)]
pub(super) enum Verification {
    Confirmed,
    Unconfirmed,
}

impl Invitation {
    const fn requests_mut(&mut self) -> Option<&mut Requests> {
        match &mut self.phase {
            Phase::Pending(requests) => Some(requests),
            Phase::Automatic(_) | Phase::Verifying { .. } => None,
        }
    }
}

impl Access {
    pub(super) fn manual(manual: HashSet<EndpointId>) -> Self {
        Self {
            manual,
            ..Self::default()
        }
    }

    pub(super) fn open(manual: HashSet<EndpointId>, path: PathBuf) -> Result<Self> {
        Ok(Self {
            paired: load(&path)?,
            path: Some(path),
            ..Self::manual(manual)
        })
    }

    pub(super) fn invite(&mut self, mode: InvitationMode) -> Result<[u8; 32]> {
        DevicePolicy::load()?.require(Feature::Pairing)?;
        let mut token = [0; 32];
        getrandom::fill(&mut token)?;
        self.invitation = Some(Invitation {
            token,
            expires: Instant::now() + LIFETIME,
            phase: match mode {
                InvitationMode::Automatic => {
                    let path = self.path.as_deref().ok_or(Error::NoPairing)?;
                    Phase::Automatic(load(path)?)
                }
                InvitationMode::Confirm => Phase::Pending(Requests::new()),
            },
        });

        Ok(token)
    }

    pub(super) fn allows(&self, peer: &EndpointId) -> bool {
        self.manual.contains(peer) || self.paired.contains(peer)
    }

    pub(super) fn has_devices(&self) -> bool {
        !self.manual.is_empty() || !self.paired.is_empty()
    }

    pub(super) const fn tracks_devices(&self) -> bool {
        self.path.is_some()
    }

    pub(super) fn refresh(&mut self) -> bool {
        self.expire();
        let Some(path) = &self.path else { return false };

        let paired = load(path).unwrap_or_default();
        if self.paired == paired {
            return false;
        }

        if let Some(Invitation {
            phase: Phase::Automatic(grants),
            ..
        }) = &self.invitation
            && !grants.is_subset(&paired)
        {
            self.invitation = None;
        }

        self.paired = paired;
        true
    }

    fn expire(&mut self) {
        if self.invitation.as_ref().is_some_and(|i| {
            i.expires <= Instant::now()
                || matches!(&i.phase, Phase::Verifying { request, .. } if request.approval.is_closed())
        })
        {
            self.invitation = None;
        }
    }

    pub(super) fn save(&mut self, peer: EndpointId) -> Result<()> {
        DevicePolicy::load()?.require(Feature::Pairing)?;
        self.invitation = None;
        let path = self.path.as_deref().ok_or(Error::NoPairing)?;
        update_paired(path, |allowed| allowed.insert(peer))?;

        self.paired.insert(peer);
        Ok(())
    }

    pub(super) fn redeem(&mut self, peer: EndpointId, supplied: &[u8; 32]) -> Result<bool> {
        DevicePolicy::load()?.require(Feature::Pairing)?;
        if self.allows(&peer) {
            return Ok(true);
        }

        self.expire();
        let Some(invite) = &self.invitation else {
            return Ok(false);
        };
        let Phase::Automatic(grants) = &invite.phase else {
            return Ok(false);
        };
        if !bool::from(invite.token.ct_eq(supplied)) {
            return Ok(false);
        }

        let path = self.path.as_deref().ok_or(Error::NoPairing)?;
        let granted = update_paired(path, |allowed| {
            grants.is_subset(allowed) && allowed.insert(peer)
        })?;
        self.invitation = None;
        if granted {
            self.paired.insert(peer);
        }
        Ok(granted)
    }

    pub(super) fn notifications(&mut self) -> Option<mpsc::Receiver<PairingEvent>> {
        if !self.confirms() {
            return None;
        }
        let (events, stream) = mpsc::channel(MAX_REQUESTS + 1);
        self.events = Some(events);
        Some(stream)
    }

    fn confirms(&self) -> bool {
        self.invitation
            .as_ref()
            .is_some_and(|i| !matches!(i.phase, Phase::Automatic(_)))
    }

    pub(super) fn request(
        &mut self,
        peer: EndpointId,
        supplied: &[u8; 32],
        code: &str,
    ) -> Option<watch::Receiver<()>> {
        self.expire();
        if self.allows(&peer) {
            return None;
        }

        let invitation = self.invitation.as_mut()?;
        if !bool::from(invitation.token.ct_eq(supplied)) {
            return None;
        }

        let requests = invitation.requests_mut()?;
        if requests.len() >= MAX_REQUESTS || requests.contains_key(code) {
            return None;
        }

        let (approval, decision) = watch::channel(());
        requests.insert(code.to_owned(), Some(Request { peer, approval }));
        Some(decision)
    }

    fn pending(&self) -> impl Iterator<Item = (&str, EndpointId)> {
        let pending = match self.invitation.as_ref().map(|invite| &invite.phase) {
            Some(Phase::Pending(requests)) => Some(requests),
            Some(Phase::Automatic(_) | Phase::Verifying { .. }) | None => None,
        };

        pending.into_iter().flatten().filter_map(|(code, slot)| {
            let request = slot.as_ref()?;
            (!request.approval.is_closed()).then_some((code.as_str(), request.peer))
        })
    }

    fn take_request(&mut self, code: &str) -> Result<(&mut Invitation, Request)> {
        self.expire();
        let invitation = self.invitation.as_mut().ok_or(Error::NoRequest)?;
        let request = invitation
            .requests_mut()
            .and_then(|requests| requests.get_mut(code)?.take())
            .filter(|request| !request.approval.is_closed())
            .ok_or(Error::NoRequest)?;

        Ok((invitation, request))
    }

    pub(super) fn finish_confirmation(
        &mut self,
        peer: EndpointId,
        code: &str,
        verification: Verification,
    ) -> Result<bool> {
        self.expire();
        let Some(Phase::Verifying {
            code: expected,
            request,
        }) = self.invitation.as_ref().map(|i| &i.phase)
        else {
            return Ok(false);
        };
        if expected != code || request.peer != peer {
            return Ok(false);
        }

        match verification {
            Verification::Confirmed => {
                self.save(peer)?;
                Ok(true)
            }
            Verification::Unconfirmed => {
                self.invitation = None;
                Ok(false)
            }
        }
    }

    fn accept(&mut self, code: &str) -> Result<()> {
        let (invitation, request) = self.take_request(code)?;
        request.approval.send(())?;
        invitation.phase = Phase::Verifying {
            code: code.to_owned(),
            request,
        };
        Ok(())
    }

    fn reject(&mut self, code: &str) -> Result<EndpointId> {
        let (_, request) = self.take_request(code)?;
        Ok(request.peer)
    }

    fn cancel(&mut self) -> Result<()> {
        self.expire();
        if !self.confirms() {
            return Err(Error::NoInvitation);
        }
        self.invitation = None;
        Ok(())
    }
}

/// Progress of a device request that requires the publisher owner's decision.
pub enum PairingEvent {
    /// The device has a live comparison code.
    Pending(String, EndpointId),
    /// The host saved the grant after a live reply.
    Paired(EndpointId),
    /// The invitation closed or the device failed to answer.
    Denied(EndpointId),
    /// The host could not save the grant.
    Failed(Error),
}

/// Owner access to one confirmation invitation. It does not keep the publisher alive.
pub struct Confirmations(Weak<Mutex<Access>>);

impl Publisher {
    /// Take the confirmation controls and event stream once for a manual invitation.
    #[must_use]
    pub fn confirmations(&mut self) -> Option<(Confirmations, mpsc::Receiver<PairingEvent>)> {
        let stream = self.events.take()?;
        Some((Confirmations(Arc::downgrade(&self.access)), stream))
    }
}

impl Confirmations {
    fn update<T>(&self, change: impl FnOnce(&mut Access) -> Result<T>) -> Result<T> {
        let access = self.0.upgrade().ok_or(Error::NoInvitation)?;
        let mut access = access.lock().map_err(|_| Error::Unavailable)?;
        change(&mut access)
    }

    /// List live comparison codes in order.
    ///
    /// # Errors
    /// Fails when the publisher has closed.
    pub fn pending(&self) -> Result<Vec<(String, EndpointId)>> {
        self.update(|access| {
            access.expire();
            Ok(access
                .pending()
                .map(|(code, peer)| (code.to_owned(), peer))
                .collect())
        })
    }

    /// Start the live challenge for the selected device.
    ///
    /// # Errors
    /// Rejects a code that no longer has a pending request.
    pub fn accept(&self, code: &str) -> Result<()> {
        self.update(|access| access.accept(code))
    }

    /// Reject a pending request and return its device identity.
    ///
    /// # Errors
    /// Rejects a code that no longer has a pending request.
    pub fn reject(&self, code: &str) -> Result<EndpointId> {
        self.update(|access| access.reject(code))
    }

    /// Cancel the invitation and all outstanding requests.
    ///
    /// # Errors
    /// Fails if there is no active confirmation invitation.
    pub fn cancel(&self) -> Result<()> {
        self.update(Access::cancel)
    }
}

/// List saved device IDs. This excludes IDs supplied for a single publisher run.
///
/// # Errors
/// Returns an error if the device path is unavailable or the saved list is
/// unreadable, malformed, or accessible to other users.
pub fn paired_devices() -> Result<BTreeSet<EndpointId>> {
    load(&kade_paths::device_grants()?)
}

/// Remove a saved device ID. Returns `false` if the list did not contain it.
///
/// # Errors
/// Returns an error if the device list cannot be read, locked, or replaced.
pub fn revoke_device(peer: EndpointId) -> Result<bool> {
    update_paired(&kade_paths::device_grants()?, |allowed| {
        allowed.remove(&peer)
    })
}

fn load(path: &Path) -> Result<BTreeSet<EndpointId>> {
    let Some(file) = kade_paths::open_private(path).map_err(Error::Devices)? else {
        return Ok(BTreeSet::new());
    };

    Ok(serde_json::from_reader(BufReader::new(file))?)
}

fn update_paired(
    path: &Path,
    change: impl FnOnce(&mut BTreeSet<EndpointId>) -> bool,
) -> Result<bool> {
    store::update(path, || {
        let mut allowed = load(path)?;
        Ok(change(&mut allowed).then_some(allowed))
    })
}

#[cfg(test)]
mod tests;
