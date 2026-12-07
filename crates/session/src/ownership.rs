//! Arbitrate PTY size independently for each terminal.
use vstd::prelude::*;

verus! {

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
/// Priority of a terminal size claim.
pub enum SizeClaim {
    /// Queue behind the current owner.
    Request,
    /// Immediately become the owner.
    Take,
}

/// One attachment and its latest priority.
pub struct Claim {
    /// Live attachment ID.
    pub id: u64,
    /// Requested priority.
    pub mode: SizeClaim,
}

/// Size ownership is independent of input control.
pub struct Ownership {
    claims: Vec<Claim>,
    owner: Option<u64>,
}

/// The owner has a current claim.
pub open spec fn present(claims: Seq<Claim>, owner: Option<u64>) -> bool {
    exists|i: int| 0 <= i < claims.len() && Some(#[trigger] claims[i].id) == owner
}

/// The most recent take wins, then the most recent request.
pub open spec fn successor(claims: Seq<Claim>, owner: Option<u64>) -> bool {
    if claims.len() == 0 {
        owner.is_none()
    } else {
        exists|i: int| 0 <= i < claims.len()
            && owner == Some(#[trigger] claims[i].id)
            && (i == claims.len() - 1 || claims[i].mode == SizeClaim::Take)
            && forall|j: int| 0 <= j < claims.len() && #[trigger] claims[j].mode == SizeClaim::Take
                ==> j <= i && claims[i].mode == SizeClaim::Take
    }
}

fn select(claims: &[Claim], current: Option<u64>) -> (owner: Option<u64>)
    ensures
        owner.is_some() == (claims@.len() > 0),
        owner.is_some() ==> present(claims@, owner),
        present(claims@, current) ==> owner == current,
        !present(claims@, current) ==> successor(claims@, owner),
{
    if claims.is_empty() {
        return None;
    }
    let mut winner = 0;
    let mut i = 0;
    while i < claims.len()
        invariant
            i <= claims.len(),
            winner < claims.len(),
            (i == 0 && winner == 0) || winner < i,
            i == 0 || winner == i - 1 || claims@[winner as int].mode == SizeClaim::Take,
            forall|j: int| 0 <= j < i && #[trigger] claims@[j].mode == SizeClaim::Take
                ==> j <= winner && claims@[winner as int].mode == SizeClaim::Take,
            forall|j: int| 0 <= j < i ==> Some(#[trigger] claims@[j].id) != current,
        decreases claims.len() - i,
    {
        if current == Some(claims[i].id) {
            return current;
        }
        if matches!(claims[i].mode, SizeClaim::Take)
            || matches!(claims[winner].mode, SizeClaim::Request) {
            winner = i;
        }
        i += 1;
    }
    Some(claims[winner].id)
}

impl Ownership {
    /// Start without a size owner.
    #[must_use]
    pub const fn empty() -> (state: Self)
        ensures state.owner().is_none(), state.claims().len() == 0,
    {
        Self { claims: Vec::new(), owner: None }
    }

    /// Claims in submission order.
    pub closed spec fn claims(&self) -> Seq<Claim> { self.claims@ }
    /// The selected attachment, if any.
    pub closed spec fn owner(&self) -> Option<u64> { self.owner }

    /// Replace a claim and report whether it now owns the size.
    pub fn claim(&mut self, claim: Claim) -> (granted: bool)
        ensures
            final(self).claims() == old(self).claims()
                .filter(|c: Claim| c.id != claim.id).push(claim),
            granted == (final(self).owner() == Some(claim.id)),
            claim.mode == SizeClaim::Take || old(self).claims().len() == 0 ==> granted,
            claim.mode == SizeClaim::Request && present(old(self).claims(), old(self).owner())
                ==> final(self).owner() == old(self).owner(),
            claim.mode == SizeClaim::Request && old(self).claims().len() > 0
                && !present(old(self).claims(), old(self).owner())
                ==> successor(old(self).claims(), final(self).owner()),
            present(final(self).claims(), final(self).owner()),
    {
        let id = claim.id;
        let current = select(&self.claims, self.owner);
        self.remove(id);
        self.owner = match (claim.mode, current) {
            (SizeClaim::Take, _) | (_, None) => Some(id),
            (SizeClaim::Request, Some(owner)) => Some(owner),
        };
        self.claims.push(claim);
        proof {
            let original = old(self).claims();
            if self.owner == Some(id) {
                assert(self.claims@[self.claims@.len() - 1].id == id);
            } else {
                let i = choose|i: int| 0 <= i < original.len()
                    && Some(#[trigger] original[i].id) == current;
                let rest = original.filter(|c: Claim| c.id != id);
                original.lemma_filter_contains(|c: Claim| c.id != id, i);
                assert(rest.contains(original[i]));
                let j = choose|j: int| 0 <= j < rest.len() && rest[j] == original[i];
                assert(Some(self.claims@[j].id) == self.owner);
            }
        }
        self.owner == Some(id)
    }

    /// Withdraw a claim. The latest take precedes all ordinary requests.
    pub fn release(&mut self, id: u64)
        ensures
            final(self).claims() == old(self).claims().filter(|c: Claim| c.id != id),
            final(self).owner() != Some(id),
            present(final(self).claims(), old(self).owner()) ==> final(self).owner() == old(self).owner(),
            !present(final(self).claims(), old(self).owner())
                ==> successor(final(self).claims(), final(self).owner()),
    {
        self.remove(id);
        self.owner = select(&self.claims, self.owner);
    }

    /// The attachment whose reported grid determines the PTY size.
    #[must_use]
    pub const fn holder(&self) -> (owner: Option<u64>)
        ensures owner == self.owner(),
    {
        self.owner
    }

    /// List claims in submission order, including all waiters.
    #[must_use]
    pub const fn entries(&self) -> (entries: &[Claim])
        ensures entries@ == self.claims(),
    {
        self.claims.as_slice()
    }

    fn remove(&mut self, id: u64)
        ensures
            final(self).owner() == old(self).owner(),
            !present(final(self).claims(), Some(id)),
            final(self).claims() == old(self).claims().filter(|c: Claim| c.id != id),
    {
        let ghost mut read: int = 0;
        let mut kept = 0;
        let ghost original = self.claims@;
        while kept < self.claims.len()
            invariant
                self.owner == old(self).owner(),
                0 <= read <= original.len(),
                kept <= self.claims.len(),
                self.claims@.take(kept as int)
                    == original.take(read).filter(|c: Claim| c.id != id),
                self.claims.len() - kept == original.len() - read,
                forall|j: int| kept <= j < self.claims.len()
                    ==> self.claims@[j] == original[read + j - kept],
                forall|j: int| 0 <= j < kept ==> #[trigger] self.claims@[j].id != id,
            decreases original.len() - read,
        {
            proof {
                assert(self.claims@[kept as int] == original[read]);
                original.take(read).lemma_filter_push(original[read], |c: Claim| c.id != id);
                assert(original.take(read + 1) =~= original.take(read).push(original[read]));
            }
            if self.claims[kept].id == id {
                self.claims.remove(kept);
            } else {
                kept += 1;
            }
            proof { read = read + 1; };
        }
        assert(self.claims@ =~= self.claims@.take(kept as int));
        assert(original =~= original.take(read));
    }
}

}

#[cfg(test)]
mod tests {
    use super::{Claim, Ownership, SizeClaim};

    #[test]
    fn release_prefers_the_latest_take_then_the_latest_request() {
        let mut state = Ownership::empty();
        let request = |id| Claim {
            id,
            mode: SizeClaim::Request,
        };
        let take = |id| Claim {
            id,
            mode: SizeClaim::Take,
        };
        assert!(state.claim(request(1)));
        assert!(state.claim(take(2)));
        assert!(state.claim(take(3)));
        assert!(!state.claim(request(4)));
        assert!(!state.claim(request(1)));
        assert_eq!(state.entries().len(), 4);
        for (id, next) in [(3, Some(2)), (2, Some(1)), (1, Some(4)), (4, None)] {
            state.release(id);
            assert_eq!(state.holder(), next);
        }
    }
}
