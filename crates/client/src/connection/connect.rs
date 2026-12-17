//! Verify terminal access before adding a machine to the saved directory.

use super::hosts::{HostLabel, SavedHost};
use super::{Client, ClientPool};
use crate::block::Priority;
use crate::host::Host;
use crate::host::recovery::Recovery;
use crate::pairing::ssh;
use crate::{Error, Result};
use async_channel::Sender;
use kade_transport::iroh::address;
use std::future;
use std::io::BufRead;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Instant;

/// A parsed host key, explicit route or one-time pairing invitation.
pub struct Destination(pub(super) address::Target);

impl Destination {
    /// Maximum input length in bytes, excluding the line ending.
    pub const MAX_BYTES: usize = address::MAX_TICKET_LEN;

    /// Read one bounded line, including invitations that must stay off the command line.
    ///
    /// # Errors
    /// Fails for an invalid or oversized destination or an input error.
    pub fn read(input: impl BufRead) -> Result<Self> {
        address::read_ticket(input)?.parse()
    }

    /// The user must keep invitations out of process arguments.
    #[must_use]
    pub const fn is_invitation(&self) -> bool {
        self.0.token.is_some()
    }

    /// True when no explicit route or address hint can reach the host.
    #[must_use]
    pub(super) fn requires_discovery(&self) -> bool {
        self.0.addr.addrs.is_empty() && self.0.hints.is_empty()
    }

    /// Protect an incomplete invitation or private address while the user edits it.
    #[must_use]
    pub fn sensitive(text: &str) -> bool {
        address::contains_ticket(text)
    }
}

impl FromStr for Destination {
    type Err = Error;
    fn from_str(input: &str) -> Result<Self> {
        address::connection(input)
            .map(Self)
            .map_err(Error::InvalidAddress)
    }
}

/// Input to an interactive connection attempt.
pub enum ConnectHost {
    /// Use OpenSSH once to authorize the device on the host.
    Ssh {
        /// SSH login or URI.
        input: String,
        /// Fixed name for the local saved route.
        label: Option<HostLabel>,
        /// Controls the OpenSSH child's standard error.
        diagnostics: ssh::Diagnostics,
    },
    /// Use a public key, a private route or a single-use invitation.
    Address(Destination),
    /// Reopen a record without copying a shared host into the local directory.
    Saved(SavedHost),
}

pub(super) enum Registration {
    Ssh(Option<HostLabel>),
    Address,
    Saved(String),
}

impl Registration {
    const fn method(&self) -> &'static str {
        match self {
            Self::Ssh(_) => "ssh",
            Self::Address => "address",
            Self::Saved(_) => "saved",
        }
    }
}

/// A verified workspace remains usable if saving its address failed.
pub struct Connected {
    /// Host with a live authenticated connection.
    pub host: Host,
    /// Saved name or the error that prevented saving it.
    pub name: Result<String>,
}

impl ClientPool {
    /// Prepare a saved host for the workspace subscription. The subscription dials on demand.
    ///
    /// # Errors
    /// Fails if the address is invalid or the device cannot start.
    ///
    /// # Panics
    /// Panics if a previous operation poisoned the pool lock.
    pub fn reopen(&self, saved: &SavedHost) -> Result<Host> {
        Ok(Host::remote(Arc::new(self.open(saved.destination()?)?)))
    }

    /// Verify terminal access on a blocking thread. Drop the receiving end
    /// of the prompt channel to cancel the attempt. Without a channel, OpenSSH
    /// uses its terminal prompts.
    ///
    /// # Errors
    /// Fails on cancellation, invalid input, an SSH error or denied access.
    ///
    /// # Panics
    /// Panics if the device pool lock is poisoned.
    pub fn connect_host(
        &self,
        source: ConnectHost,
        questions: Option<&Sender<ssh::Question>>,
    ) -> Result<Connected> {
        let canceled = || questions.is_some_and(Sender::is_closed);
        if canceled() {
            return Err(Error::Canceled("Connection"));
        }
        let start = Instant::now();
        let (client, registration) = match source {
            ConnectHost::Ssh {
                input,
                label,
                diagnostics,
            } => {
                let device = self.device()?;
                let target = ssh::authorize(&input, device.id(), questions, diagnostics)?;
                (Client::new(target, device), Registration::Ssh(label))
            }
            ConnectHost::Address(address) => (self.open(address)?, Registration::Address),
            ConnectHost::Saved(host) => (
                self.client(host.address())?,
                Registration::Saved(host.label),
            ),
        };
        let dial = Instant::now();
        let recovery = Recovery::new(Host::remote_identity(&client));
        recovery
            .probe(
                Priority::User,
                || !canceled(),
                || {
                    client.verify_terminal(async {
                        match questions {
                            Some(questions) => questions.closed().await,
                            None => future::pending().await,
                        }
                    })
                },
            )
            .ok_or(Error::Canceled("Connection"))??;
        tracing::debug!(
            method = registration.method(),
            setup_ms = (dial - start).as_millis(),
            verification_ms = dial.elapsed().as_millis(),
            "Verified host connection"
        );
        if canceled() {
            return Err(Error::Canceled("Connection"));
        }
        let name = client.remember(registration);
        Ok(Connected {
            host: Host::remote(Arc::new(client)),
            name,
        })
    }
}
