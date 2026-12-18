//! Short-lived operation results scoped to a host run and an authenticated caller.

use crate::admission::Caller;
use crate::{Error, Result};
use serde::Serialize;
use std::collections::VecDeque;
use std::hash::{BuildHasher as _, RandomState};
use std::time::{Duration, Instant};

const LIFETIME: Duration = Duration::from_secs(60);
const CAPACITY: usize = 128;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Attempt<K> {
    caller: Caller,
    id: K,
    arguments: u64,
}

struct Entry<T, K> {
    attempt: Attempt<K>,
    committed: Instant,
    value: T,
}

pub(super) struct Receipts<T, K> {
    arguments: RandomState,
    entries: VecDeque<Entry<T, K>>,
}

impl<T, K> Default for Receipts<T, K> {
    fn default() -> Self {
        Self {
            arguments: RandomState::new(),
            entries: VecDeque::new(),
        }
    }
}

impl<T: Clone, K: Copy + Eq> Receipts<T, K> {
    pub(super) fn attempt(
        &self,
        caller: Caller,
        id: K,
        arguments: impl Serialize,
    ) -> Result<Attempt<K>> {
        Ok(self.encoded_attempt(caller, id, &serde_json::to_vec(&arguments)?))
    }

    pub(super) fn encoded_attempt(&self, caller: Caller, id: K, arguments: &[u8]) -> Attempt<K> {
        Attempt {
            caller,
            id,
            arguments: self.arguments.hash_one(arguments),
        }
    }

    fn entry(&mut self, caller: Caller, id: K) -> Option<&Entry<T, K>> {
        let now = Instant::now();
        while self
            .entries
            .front()
            .is_some_and(|entry| now.duration_since(entry.committed) >= LIFETIME)
        {
            self.entries.pop_front();
        }
        self.entries
            .iter()
            .find(|entry| entry.attempt.caller == caller && entry.attempt.id == id)
    }

    pub(crate) fn resolve(&mut self, caller: Caller, id: K) -> Option<&T> {
        self.entry(caller, id).map(|entry| &entry.value)
    }

    pub(super) fn lookup(&mut self, attempt: &Attempt<K>) -> Result<Option<T>> {
        let Some(entry) = self.entry(attempt.caller, attempt.id) else {
            return Ok(None);
        };
        if entry.attempt.arguments != attempt.arguments {
            return Err(Error::RequestConflict);
        }
        Ok(Some(entry.value.clone()))
    }

    pub(super) fn commit(&mut self, attempt: Attempt<K>, value: &T) {
        if self.entries.len() == CAPACITY {
            self.entries.pop_front();
        }
        self.entries.push_back(Entry {
            attempt,
            committed: Instant::now(),
            value: value.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{CAPACITY, Caller, LIFETIME, Receipts};
    use anyhow::Result;
    use kade_protocol::RequestId;
    use std::time::Instant;

    fn key(number: usize) -> RequestId {
        RequestId::new((number as u128).to_be_bytes()).unwrap()
    }

    #[test]
    fn replay_does_not_extend_a_launch_receipt() -> Result<()> {
        let mut receipts = Receipts::default();
        let caller = Caller::Local;
        let first = receipts.attempt(caller, key(1), "build")?;
        receipts.commit(first, &42);
        let retry = receipts.attempt(caller, key(1), "build")?;
        let conflict = receipts.attempt(caller, key(1), "test")?;
        receipts.lookup(&conflict).unwrap_err();
        assert_eq!(receipts.resolve(Caller::Device([1; 32]), key(1)), None);
        assert_eq!(receipts.lookup(&retry)?, Some(42));

        receipts.entries[0].committed = Instant::now().checked_sub(LIFETIME).unwrap();
        assert_eq!(receipts.lookup(&retry)?, None);
        assert_eq!(receipts.resolve(caller, key(1)), None);
        Ok(())
    }

    #[test]
    fn capacity_evicts_the_first_launch_even_if_it_was_just_read() -> Result<()> {
        let mut receipts = Receipts::default();
        let caller = Caller::Local;
        for number in 1..=CAPACITY {
            receipts.commit(receipts.attempt(caller, key(number), ())?, &number);
        }
        assert_eq!(receipts.resolve(caller, key(1)), Some(&1));
        let last = CAPACITY + 1;
        receipts.commit(receipts.attempt(caller, key(last), ())?, &last);
        assert_eq!(receipts.resolve(caller, key(1)), None);
        assert_eq!(receipts.resolve(caller, key(2)), Some(&2));
        assert_eq!(receipts.resolve(caller, key(last)), Some(&last));
        Ok(())
    }
}
