//! Share this device's endpoint between clients for different hosts.

use super::{Client, Destination};
use crate::Result;
use kade_transport::iroh::{Device, Error as TransportError};
use std::mem;
use std::sync::{Arc, Mutex as StdMutex};

/// Clients from the same pool share a device identity and network endpoint.
#[derive(Clone, Default)]
pub struct ClientPool(Arc<StdMutex<PoolState>>);

#[derive(Default)]
enum PoolState {
    #[default]
    Empty,
    Ready(Arc<Device>),
    Closed,
}

impl PoolState {
    fn acquire(&mut self) -> Result<Arc<Device>> {
        match self {
            Self::Ready(device) => Ok(Arc::clone(device)),
            Self::Empty => {
                let device = Arc::new(Device::local()?);
                *self = Self::Ready(Arc::clone(&device));
                Ok(device)
            }
            Self::Closed => Err(TransportError::Closed.into()),
        }
    }
}

impl ClientPool {
    /// Use a device with an existing identity and route policy.
    #[must_use]
    pub fn with_device(device: Arc<Device>) -> Self {
        Self(Arc::new(StdMutex::new(PoolState::Ready(device))))
    }

    /// Prepare a connection from a host key, explicit route or pairing invitation.
    /// Network activity starts when the client first contacts the host.
    ///
    /// # Errors
    /// Returns an error for an invalid address, a closed pool, or a failure
    /// to open the device identity or start the transport.
    ///
    /// # Panics
    /// Panics if a previous operation poisoned the pool lock.
    pub fn client(&self, text: &str) -> Result<Client> {
        self.open(text.parse()?)
    }

    /// Prepare a client for an already parsed destination.
    ///
    /// # Errors
    /// Fails if the device cannot start or the pool is closed.
    ///
    /// # Panics
    /// Panics if a previous operation poisoned the pool lock.
    pub fn open(&self, destination: Destination) -> Result<Client> {
        Ok(Client::new(destination.0, self.device()?))
    }

    /// Get the same device that this pool uses to open clients.
    ///
    /// # Errors
    /// Fails if the pool closed or the transport could not start.
    ///
    /// # Panics
    /// Panics if a previous operation poisoned the pool lock.
    pub fn device(&self) -> Result<Arc<Device>> {
        self.0.lock().expect("Iroh device").acquire()
    }

    /// Close the shared endpoint and prevent new clients on every copy of the pool.
    /// Call this from a blocking thread. Repeated calls have no effect.
    ///
    /// # Panics
    /// Panics if the pool lock is poisoned or if the caller tries to block
    /// on a live endpoint from within an asynchronous runtime.
    pub fn close(&self) {
        let prior = mem::replace(&mut *self.0.lock().expect("Iroh device"), PoolState::Closed);

        if let PoolState::Ready(device) = prior {
            device.close();
        }
    }
}
