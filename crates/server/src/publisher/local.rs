//! The publisher trusts the account that owns the local workspace sockets.

mod unix;

pub(super) use unix::{OwnerListener, connect, workspace_socket};

use std::io;
use tokio::signal::unix::{Signal, SignalKind, signal};

pub(super) struct Stop {
    interrupt: Signal,
    terminate: Signal,
}

impl Stop {
    pub(super) fn listen() -> io::Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
        })
    }

    pub(super) async fn wait(&mut self) {
        tokio::select! {
            _ = self.interrupt.recv() => (),
            _ = self.terminate.recv() => (),
        }
    }
}
