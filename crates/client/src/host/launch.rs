//! A lost reply permits a lookup of the original launch, never a second launch.

mod window;

pub use self::window::WindowLaunch;
use super::Host;
use crate::block::Priority;
use crate::session::structure::{Admission, LaunchBinding, Reply};
use crate::terminal::Attachment;
use crate::{Error, PaneBinding, PaneId, Result, Stream};
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::api::framing::launch;
use kade_protocol::terminal;
use std::sync::mpsc;

/// The launch result determines which input is still valid.
pub enum Registration {
    /// The initial request completed. The viewer can send queued input.
    Started(Attachment),
    /// A lookup found a running process. Drop input from the lost connection.
    Recovered(Attachment),
}

/// A viewer waiting for the host order to admit its terminal launch.
pub struct PendingLaunch {
    pane: PaneId,
    admission: mpsc::Receiver<Admission>,
    pub(crate) binding: LaunchBinding,
}

impl PendingLaunch {
    /// Give the sender to the structure edit and retain the receiver on the viewer.
    #[must_use]
    pub(crate) fn new(pane: PaneId, binding: LaunchBinding) -> (Self, mpsc::Sender<Admission>) {
        let (sender, admission) = mpsc::channel();
        (
            Self {
                pane,
                admission,
                binding,
            },
            sender,
        )
    }

    pub(crate) const fn pane(&self) -> PaneId {
        self.pane
    }

    /// Consume a simulated launch without opening a stream.
    #[cfg(feature = "simulation")]
    #[must_use]
    pub fn take_grid(&self) -> Option<terminal::GridSize> {
        Some(self.admission.try_recv().ok()?.grid.into())
    }

    /// Wait on a worker, publish exactly one placement result, then release the stream.
    /// A canceled request or a dropped recipient cannot attach to the process.
    pub fn register(
        self,
        name: &str,
        active: impl Fn() -> bool,
        notify: impl FnOnce(Reply) -> bool,
    ) -> Option<(Host, Registration)> {
        let Admission {
            host,
            request,
            grid,
            target,
        } = self.admission.recv().ok()?;
        request.wait().ok()?;
        let result = target.and_then(|target| {
            let attempt = target.request(&request, name, grid);
            host.recovery()
                .attach(Priority::User, &active, || {
                    launch(&attempt, &active, |next| host.open_launch(next))
                })
                .ok_or(Error::Canceled("Pane launch"))?
        });
        match result {
            Ok(saved) => notify(Reply::Registered {
                request,
                terminal: PaneBinding {
                    pane: self.pane,
                    process: saved.placement.terminal.process,
                },
                entry: saved.placement.destination,
                version: saved.placement.version,
            })
            .then_some((host, saved.stream)),
            Err(error) => {
                notify(Reply::Edited(request, Err(error)));
                None
            }
        }
    }
}

/// The committed placement and the matching terminal connection.
struct Registered {
    /// The exact process, destination and workspace revision.
    placement: PlacementReceipt,
    /// The stream and its policy for queued input.
    stream: Registration,
}

impl Registered {
    fn connected(
        (receipt, link): (launch::Receipt, Stream),
        handoff: fn(Attachment) -> Registration,
    ) -> Self {
        let attachment = Attachment {
            link,
            pending: terminal::PendingAttachment {
                process: receipt.placement.terminal.process,
                first: (terminal::CURSOR, receipt.position.encode().to_vec()),
            },
        };

        Self {
            placement: receipt.placement,
            stream: handoff(attachment),
        }
    }
}

fn launch(
    request: &launch::Request,
    active: impl Fn() -> bool,
    mut open: impl FnMut(&launch::Request) -> Result<(launch::Receipt, Stream)>,
) -> Result<Registered> {
    match open(request) {
        Ok(opened) => Ok(Registered::connected(opened, Registration::Started)),
        Err(Error::Unconfirmed(launch)) if active() => {
            let found = open(&request.resolve()).map_err(|lookup| Error::Lookup {
                launch,
                lookup: Box::new(lookup),
            })?;
            Ok(Registered::connected(found, Registration::Recovered))
        }
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests;
