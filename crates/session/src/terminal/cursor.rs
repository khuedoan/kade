use vstd::prelude::*;

verus! {

/// One shell lifetime, independent of its pane name, layout and viewers.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Structural)]
pub struct StreamId(pub [u8; 16]);

/// A boundary in one shell's output and resize history.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Cursor {
    stream: StreamId,
    revision: u64,
}

impl View for Cursor {
    type V = (StreamId, u64);

    closed spec fn view(&self) -> Self::V {
        (self.stream, self.revision)
    }
}

impl Cursor {
    /// Identify a boundary reported by a host.
    #[must_use]
    pub const fn new(stream: StreamId, revision: u64) -> (cursor: Self)
        ensures cursor@ == (stream, revision),
    {
        Self { stream, revision }
    }

    /// Return the identity shared by all viewers of this stream.
    #[must_use]
    pub const fn stream(self) -> (stream: StreamId)
        ensures stream == self@.0,
    {
        self.stream
    }

    /// Count of completed changes.
    #[must_use]
    pub const fn revision(self) -> (revision: u64)
        ensures revision == self@.1,
    {
        self.revision
    }

    /// Advance exactly once. Exhaustion requires a fresh snapshot.
    #[must_use]
    pub fn advance(self) -> (next: Option<Self>)
        ensures
            next.is_some() == (self@.1 < u64::MAX),
            next matches Some(c) ==> c@.0 == self@.0 && c@.1 == self@.1 + 1,
    {
        Some(Self::new(self.stream, self.revision.checked_add(1)?))
    }

    /// Number of records to replay, if this cursor can follow the saved one.
    #[must_use]
    pub fn distance_from(self, saved: Self) -> (distance: Option<usize>)
        ensures
            distance.is_some() <==> self@.0 == saved@.0 && saved@.1 <= self@.1 <= saved@.1 + usize::MAX,
            distance matches Some(n) ==> n == self@.1 - saved@.1,
    {
        if self.stream != saved.stream {
            return None;
        }
        usize::try_from(self.revision.checked_sub(saved.revision)?).ok()
    }
}

}
