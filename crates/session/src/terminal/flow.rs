//! Admission decisions for bounded streams.

use vstd::prelude::*;

verus! {

/// Only a position already issued to this viewer and within the host window can submit input.
#[must_use]
pub const fn admits(applied: u64, delivered: u64, published: u64, window: u64) -> (allowed: bool)
    ensures allowed <==> applied <= delivered && applied <= published <= applied + window,
{
    applied <= delivered && applied <= published && published - applied <= window
}

/// Reserve capacity for a queued write, including a minimum charge for an empty batch.
#[must_use]
pub const fn reserve(available: usize, bytes: usize, minimum: usize) -> (left: Option<usize>)
    ensures
        left.is_some() <==> bytes <= available && minimum <= available,
        left matches Some(n) ==> n + bytes <= available && n + minimum <= available
            && (n + bytes == available || n + minimum == available),
{
    available.checked_sub(if bytes < minimum { minimum } else { bytes })
}

}
