use vstd::prelude::*;

verus! {

const RECONNECT_LIMIT: usize = 32;

/// One client across all of its connections.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Structural)]
pub struct ClientKey(pub u128);

/// Taking control outranks asking for it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Structural)]
pub enum Priority {
    /// The client took control from someone.
    Taken,
    /// The client waited for its turn.
    Requested,
}

/// A client that owns a pane or waits for it.
#[derive(Clone, Copy, Debug)]
pub struct Claimant {
    /// The client, however often it reconnects.
    pub key: ClientKey,
    /// Its latest attachment. An attachment ID is never used again.
    pub attachment: u64,
    /// Its place among the waiters.
    pub priority: Priority,
}

#[derive(Clone, Copy)]
enum Owner {
    Automatic(u64),
    Explicit(Claimant),
}

impl Owner {
    spec fn id(self) -> u64 {
        match self {
            Self::Automatic(id) => id,
            Self::Explicit(claim) => claim.attachment,
        }
    }

    const fn attachment(self) -> (id: u64)
        ensures id == self.id(),
    {
        match self {
            Self::Automatic(id) => id,
            Self::Explicit(claim) => claim.attachment,
        }
    }
}

/// Ownership of one pane. Waiters keep their place while they are disconnected, but only a
/// connected client can receive control.
#[derive(Default)]
pub struct Claims {
    owner: Option<Owner>,
    waiting: Vec<Claimant>,
    reconnect: Vec<Claimant>,
}

spec fn waits_for(claims: Seq<Claimant>, key: ClientKey) -> bool {
    exists|i: int| 0 <= i < claims.len() && #[trigger] claims[i].key == key
}

spec fn distinct(claims: Seq<Claimant>) -> bool {
    forall|i: int, j: int|
        0 <= i < j < claims.len() ==> #[trigger] claims[i].key != #[trigger] claims[j].key
}

const fn connected(live: &[u64], id: u64) -> (found: bool)
    ensures found == live@.contains(id),
{
    let mut i = 0;
    while i < live.len()
        invariant i <= live.len(), forall|j: int| 0 <= j < i ==> live@[j] != id,
        decreases live.len() - i,
    {
        if live[i] == id {
            return true;
        }
        i += 1;
    }
    false
}

const fn position(claims: &[Claimant], key: ClientKey) -> (found: Option<usize>)
    ensures
        match found {
            Some(i) => i < claims.len() && claims@[i as int].key == key,
            None => !waits_for(claims@, key),
        },
{
    let mut i = 0;
    while i < claims.len()
        invariant i <= claims.len(), forall|j: int| 0 <= j < i ==> (#[trigger] claims@[j]).key != key,
        decreases claims.len() - i,
    {
        if claims[i].key.0 == key.0 {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn forget_all(claims: &mut Vec<Claimant>, key: ClientKey)
    ensures !waits_for(final(claims)@, key),
{
    let mut i = 0;
    while i < claims.len()
        invariant i <= claims.len(), forall|j: int| 0 <= j < i ==> (#[trigger] claims@[j]).key != key,
        decreases claims.len() - i,
    {
        if claims[i].key.0 == key.0 {
            claims.remove(i);
        } else {
            i += 1;
        }
    }
}

impl Claims {
    /// The attachment that has control. It stays automatic until another client asks for it.
    pub closed spec fn holder(&self) -> Option<u64> {
        match self.owner {
            Some(owner) => Some(owner.id()),
            None => None,
        }
    }

    /// The client that claimed control.
    pub closed spec fn claimant(&self) -> Option<Claimant> {
        match self.owner {
            Some(Owner::Explicit(claim)) => Some(claim),
            _ => None,
        }
    }

    /// No client waits twice, and an owner never waits for itself.
    pub closed spec fn valid(&self) -> bool {
        distinct(self.waiting@)
            && (self.owner matches Some(Owner::Explicit(owner)) ==> !waits_for(self.waiting@, owner.key))
    }

    /// The owner is connected. A pane has no owner only if no connected client waits.
    pub closed spec fn settled(&self, live: Seq<u64>) -> bool {
        match self.owner {
            Some(owner) => live.contains(owner.id()),
            None => forall|i: int|
                0 <= i < self.waiting.len() ==> !live.contains(
                    (#[trigger] self.waiting@[i]).attachment,
                ),
        }
    }

    /// This client still has a place in the queue.
    pub closed spec fn queued(&self, key: ClientKey) -> bool {
        waits_for(self.waiting@, key)
    }

    /// This client owned the pane before it disconnected.
    pub closed spec fn may_return(&self, key: ClientKey) -> bool {
        waits_for(self.reconnect@, key)
    }

    /// A pane without claims.
    #[must_use]
    pub const fn new() -> (new: Self)
        ensures new.valid(), new.holder().is_none(),
    {
        Self { owner: None, waiting: Vec::new(), reconnect: Vec::new() }
    }

    /// The attachment that has control. It stays automatic until another client asks for it.
    #[must_use]
    pub const fn owner(&self) -> (owner: Option<u64>)
        ensures owner == self.holder(),
    {
        match self.owner {
            Some(owner) => Some(owner.attachment()),
            None => None,
        }
    }

    /// Whether the owner claimed control.
    #[must_use]
    pub const fn claimed(&self) -> (claimed: bool)
        ensures claimed == self.claimant().is_some(),
    {
        matches!(self.owner, Some(Owner::Explicit(_)))
    }

    /// All waiters in order, including disconnected ones.
    #[must_use]
    pub const fn waiting(&self) -> &[Claimant] {
        self.waiting.as_slice()
    }

    fn forget_waiter(&mut self, key: ClientKey) -> (found: Option<Claimant>)
        requires distinct(old(self).waiting@),
        ensures
            distinct(final(self).waiting@),
            !waits_for(final(self).waiting@, key),
            found.is_some() == waits_for(old(self).waiting@, key),
            final(self).waiting.len() == old(self).waiting.len() - (if waits_for(old(self).waiting@, key) { 1int } else { 0 }),
            forall|k: ClientKey| waits_for(final(self).waiting@, k) ==> waits_for(old(self).waiting@, k),
            forall|j: int|
                0 <= j < final(self).waiting.len() ==> old(self).waiting@.contains(
                    #[trigger] final(self).waiting@[j],
                ),
            final(self).owner == old(self).owner,
            final(self).reconnect == old(self).reconnect,
    {
        let i = position(&self.waiting, key)?;
        let removed = self.waiting.remove(i);
        assert(forall|j: int| 0 <= j < self.waiting.len() ==> #[trigger] self.waiting@[j] == old(self).waiting@[if j < i { j } else { j + 1 }]);
        Some(removed)
    }

    fn enqueue(&mut self, entry: Claimant)
        requires distinct(old(self).waiting@), !waits_for(old(self).waiting@, entry.key),
        ensures
            distinct(final(self).waiting@),
            forall|k: ClientKey|
                waits_for(final(self).waiting@, k) ==> k == entry.key || waits_for(old(self).waiting@, k),
            final(self).owner == old(self).owner,
            final(self).reconnect == old(self).reconnect,
    {
        let mut index = 0;
        if matches!(entry.priority, Priority::Requested) {
            while index < self.waiting.len() && matches!(self.waiting[index].priority, Priority::Taken)
                invariant index <= self.waiting.len(), *self == *old(self),
                decreases self.waiting.len() - index,
            {
                index += 1;
            }
        }
        self.waiting.insert(index, entry);
        assert(forall|j: int| 0 <= j < self.waiting.len() ==> #[trigger] self.waiting@[j] == if j == index { entry } else { old(self).waiting@[if j < index { j } else { j - 1 }] });
    }

    fn replace(&mut self, entry: Claimant)
        requires old(self).valid(),
        ensures
            final(self).valid(),
            final(self).owner == Some(Owner::Explicit(entry)),
            final(self).reconnect == old(self).reconnect,
    {
        self.forget_waiter(entry.key);
        let previous = self.owner;
        self.owner = Some(Owner::Explicit(entry));
        match previous {
            Some(Owner::Explicit(previous)) if previous.key.0 != entry.key.0 => {
                self.enqueue(previous);
            },
            _ => {},
        }
    }

    fn advance(&mut self, live: &[u64])
        requires distinct(old(self).waiting@),
        ensures
            final(self).owner.is_some() <==> exists|i: int| 0 <= i < old(self).waiting.len()
                && live@.contains((#[trigger] old(self).waiting@[i]).attachment),
            final(self).owner.is_some() ==> exists|i: int| 0 <= i < old(self).waiting.len()
                && final(self).claimant() == Some(#[trigger] old(self).waiting@[i])
                && forall|j: int| 0 <= j < i ==> !live@.contains((#[trigger] old(self).waiting@[j]).attachment),
            final(self).valid(),
            final(self).settled(live@),
            final(self).reconnect == old(self).reconnect,
    {
        self.owner = None;
        let mut i = 0;
        while i < self.waiting.len()
            invariant
                i <= self.waiting.len(),
                self.owner.is_none(),
                self.waiting@ == old(self).waiting@,
                distinct(self.waiting@),
                self.reconnect == old(self).reconnect,
                forall|j: int| 0 <= j < i ==> !live@.contains((#[trigger] self.waiting@[j]).attachment),
            decreases self.waiting.len() - i,
        {
            let next = self.waiting[i];
            if connected(live, next.attachment) {
                self.forget_waiter(next.key);
                self.owner = Some(Owner::Explicit(next));
                assert(self.claimant() == Some(old(self).waiting@[i as int]));
                return;
            }
            i += 1;
        }
    }

    /// Take control now. The previous owner waits first in line.
    pub fn take(&mut self, key: ClientKey, attachment: u64, live: &[u64])
        requires old(self).valid(),
        ensures
            final(self).valid(),
            final(self).claimant() == Some(
                Claimant { key, attachment, priority: Priority::Taken },
            ),
    {
        self.replace(Claimant { key, attachment, priority: Priority::Taken });
        self.reconnect.clear();

        let mut i = 0;
        while i < self.waiting.len()
            invariant
                i <= self.waiting.len(),
                self.valid(),
                self.owner == Some(
                    Owner::Explicit(Claimant { key, attachment, priority: Priority::Taken }),
                ),
            decreases self.waiting.len() - i,
        {
            let waiter = self.waiting[i];
            if connected(live, waiter.attachment) {
                i += 1;
            } else {
                assert(waits_for(self.waiting@, waiter.key));
                self.forget_waiter(waiter.key);
            }
        }
    }

    /// Ask for control. A former owner that returns gets it back unless someone took it since.
    /// `active` is the attachment that controls the pane now, with or without a claim.
    pub fn request(&mut self, key: ClientKey, attachment: u64, active: Option<u64>)
        requires old(self).valid(),
        ensures
            final(self).valid(),
            final(self).holder().is_some(),
            !old(self).may_return(key) && old(self).queued(key)
                ==> forall|owner: ClientKey| #[trigger] final(self).may_return(owner) == old(self).may_return(owner),
            old(self).holder().is_some() && active == old(self).holder()
                && active != Some(attachment) && !old(self).may_return(key)
                && !(old(self).claimant() matches Some(claim) && claim.key == key)
                ==> final(self).holder() == old(self).holder()
                && final(self).claimant() == old(self).claimant(),
    {
        if let Some(i) = position(&self.reconnect, key) {
            let priority = self.reconnect[i].priority;
            self.reconnect.truncate(i);
            self.replace(Claimant { key, attachment, priority });
            return;
        }
        match self.owner {
            Some(Owner::Explicit(owner)) if owner.key.0 == key.0 => {
                self.owner = Some(Owner::Explicit(Claimant { attachment, ..owner }));
                return;
            },
            _ => {},
        }
        match active {
            Some(other) if other != attachment => {
                if self.owner.is_none() {
                    self.owner = Some(Owner::Automatic(other));
                }
                if let Some(i) = position(&self.waiting, key) {
                    let entry = self.waiting[i];
                    self.waiting.set(i, Claimant { attachment, ..entry });
                } else {
                    self.enqueue(Claimant { key, attachment, priority: Priority::Requested });
                }
            },
            _ => {
                let saved = self.forget_waiter(key);
                if active.is_none() && saved.is_none() {
                    self.reconnect.clear();
                }
                let priority = match (self.owner, saved) {
                    (Some(Owner::Explicit(owner)), _) => owner.priority,
                    (Some(Owner::Automatic(_)), _) => Priority::Taken,
                    (None, Some(waiter)) => waiter.priority,
                    (None, None) => Priority::Requested,
                };
                self.replace(Claimant { key, attachment, priority });
            },
        }
    }

    /// Stop waiting or give control to the first connected waiter.
    pub fn release(&mut self, key: ClientKey, attachment: u64, live: &[u64])
        requires old(self).valid(),
        ensures
            final(self).valid(),
            !final(self).may_return(key),
            old(self).holder() != Some(attachment)
                && !(old(self).claimant() matches Some(claim) && claim.key == key)
                ==> final(self).holder() == old(self).holder()
                && final(self).claimant() == old(self).claimant(),
    {
        self.forget_waiter(key);
        forget_all(&mut self.reconnect, key);

        let owns = match self.owner {
            Some(Owner::Explicit(owner)) => owner.key.0 == key.0 || owner.attachment == attachment,
            Some(Owner::Automatic(id)) => id == attachment,
            None => false,
        };
        if owns {
            self.reconnect.clear();
            self.advance(live);
        }
    }

    /// Hand control on after a disconnect. Call this after every change to the attachments.
    pub fn reconcile(&mut self, live: &[u64])
        requires old(self).valid(),
        ensures
            final(self).valid(),
            final(self).settled(live@),
            old(self).claimant() matches Some(claim) ==> live@.contains(claim.attachment)
                ==> final(self).claimant() == old(self).claimant(),
    {
        match self.owner {
            None => self.advance(live),
            Some(owner) => if !connected(live, owner.attachment()) {
                if let Owner::Explicit(entry) = owner {
                    if self.reconnect.len() >= RECONNECT_LIMIT {
                        self.reconnect.remove(0);
                    }
                    self.reconnect.push(entry);
                }
                self.advance(live);
            } else if let Owner::Automatic(_) = owner {
                let mut waited = false;
                let mut i = 0;
                while i < self.waiting.len() && !waited
                    invariant
                        i <= self.waiting.len(),
                        *self == *old(self),
                        !waited ==> forall|j: int| 0 <= j < i ==> !live@.contains((#[trigger] self.waiting@[j]).attachment),
                    decreases self.waiting.len() - i,
                {
                    waited = connected(live, self.waiting[i].attachment);
                    i += 1;
                }
                if !waited {
                    self.owner = None;
                }
            },
        }
    }

    /// Drop the oldest disconnected waiter once more than `limit` clients wait.
    pub fn trim(&mut self, limit: usize, live: &[u64])
        requires old(self).valid(), old(self).settled(live@),
        ensures
            final(self).valid(),
            final(self).settled(live@),
            final(self).holder() == old(self).holder(),
            final(self).claimant() == old(self).claimant(),
    {
        if self.waiting.len() <= limit {
            return;
        }
        let mut oldest: Option<Claimant> = None;
        let mut i = 0;
        while i < self.waiting.len()
            invariant i <= self.waiting.len(), *self == *old(self),
            decreases self.waiting.len() - i,
        {
            let waiter = self.waiting[i];
            let newer = matches!(oldest, Some(other) if other.attachment <= waiter.attachment);
            if !newer && !connected(live, waiter.attachment) {
                oldest = Some(waiter);
            }
            i += 1;
        }
        if let Some(waiter) = oldest {
            self.forget_waiter(waiter.key);
        }
    }
}

}
