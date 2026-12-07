use vstd::prelude::*;

verus! {

enum Phase<P, S> {
    Running { pty: P, reading: bool },
    Draining(S),
    Finished(S),
    Held(S),
}

/// Exit and end of output arrive in either order. The PTY stays open until the process exits,
/// because closing it hangs up a process that has only closed its output.
pub struct Lifecycle<P, S>(Phase<P, S>);

impl<P, S> Lifecycle<P, S> {
    /// The exit status, once known.
    pub closed spec fn status(&self) -> Option<S> {
        match self.0 {
            Phase::Running { .. } => None,
            Phase::Draining(s) | Phase::Finished(s) | Phase::Held(s) => Some(s),
        }
    }

    /// Output can still arrive.
    pub closed spec fn open(&self) -> bool {
        match self.0 {
            Phase::Running { reading, .. } => reading,
            Phase::Draining(_) => true,
            Phase::Finished(_) | Phase::Held(_) => false,
        }
    }

    /// The final screen waits for the user.
    pub closed spec fn waits(&self) -> bool {
        self.0 is Held
    }

    /// Start a process with an open terminal.
    #[must_use]
    pub const fn new(pty: P) -> (new: Self)
        ensures new.status().is_none(), new.open(), !new.waits(),
    {
        Self(Phase::Running { pty, reading: true })
    }

    /// The terminal, until the process exits.
    #[must_use]
    pub const fn pty(&self) -> (pty: Option<&P>)
        ensures pty.is_some() == self.status().is_none(),
    {
        match &self.0 {
            Phase::Running { pty, .. } => Some(pty),
            _ => None,
        }
    }

    /// Whether to accept more output.
    #[must_use]
    pub const fn reading(&self) -> (reading: bool)
        ensures reading == self.open(),
    {
        match &self.0 {
            Phase::Running { reading, .. } => *reading,
            Phase::Draining(_) => true,
            Phase::Finished(_) | Phase::Held(_) => false,
        }
    }

    /// Whether input and replies can still reach the process.
    #[must_use]
    pub const fn accepts_changes(&self) -> (accepts: bool)
        ensures accepts == (self.status().is_none() && self.open()),
    {
        matches!(&self.0, Phase::Running { reading: true, .. })
    }

    /// The status to publish, once the final screen is complete.
    #[must_use]
    pub const fn finished(&self) -> (status: Option<&S>)
        ensures
            status.is_some() == (self.status().is_some() && !self.open() && !self.waits()),
            status matches Some(s) ==> self.status() == Some(*s),
    {
        match &self.0 {
            Phase::Finished(status) => Some(status),
            _ => None,
        }
    }

    /// Whether the final screen waits for the user.
    #[must_use]
    pub const fn held(&self) -> (held: bool)
        ensures held == self.waits(),
    {
        matches!(&self.0, Phase::Held(_))
    }

    /// Record the exit and close the terminal. Only the first status counts.
    pub fn exited(&mut self, status: S)
        ensures
            old(self).status().is_some() ==> *final(self) == *old(self),
            old(self).status().is_none() ==> final(self).status() == Some(status),
            final(self).open() == old(self).open(),
            final(self).waits() == old(self).waits(),
    {
        if let Phase::Running { reading, .. } = &self.0 {
            self.0 = if *reading { Phase::Draining(status) } else { Phase::Finished(status) };
        }
    }

    /// Record the end of output. It never changes the status or closes the terminal.
    pub fn output_closed(&mut self)
        where S: Copy
        ensures
            final(self).status() == old(self).status(),
            !final(self).open(),
            final(self).waits() == old(self).waits(),
    {
        match &mut self.0 {
            Phase::Running { reading, .. } => *reading = false,
            Phase::Draining(status) => {
                let status = *status;
                self.0 = Phase::Finished(status);
            },
            Phase::Finished(_) | Phase::Held(_) => {},
        }
    }

    /// Keep a finished screen until the user dismisses it.
    pub fn hold(&mut self)
        where S: Copy
        ensures
            final(self).status() == old(self).status(),
            final(self).open() == old(self).open(),
            final(self).waits() == (old(self).status().is_some() && !old(self).open()),
    {
        if let Phase::Finished(status) = &self.0 {
            let status = *status;
            self.0 = Phase::Held(status);
        }
    }
}

}
