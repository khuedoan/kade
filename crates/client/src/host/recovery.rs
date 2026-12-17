//! Limit connection attempts across all hosts and all views of one host.
use crate::block::Priority;
use crate::block::scheduler::{self, Service};
use crate::{Error, Result};
use kade_protocol::api::block::BlockKind;

use crate::api::Subscription;
use crate::host::Event;
use crate::{Endpoint, Stream};
use kade_protocol::api::activity::{ActivityDecoder, ActivityUpdate};
use kade_protocol::frame;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

/// All callers use the same canonical key for one host.
pub struct Recovery(Arc<str>);

#[derive(Default)]
pub(crate) struct RetryDelay {
    lock: Mutex<()>,
    canceled: Condvar,
}

impl RetryDelay {
    pub(crate) fn cancel(&self) {
        let _guard = self.lock.lock().expect("retry delay");
        self.canceled.notify_one();
    }

    fn wait(&self, delay: Duration, active: impl Fn() -> bool) {
        let guard = self.lock.lock().expect("retry delay");
        drop(
            self.canceled
                .wait_timeout_while(guard, delay, |()| active())
                .expect("retry delay"),
        );
    }
}

#[derive(Default)]
struct Backoff(u64);

impl Backoff {
    const fn priority(&self) -> Priority {
        if self.0 == 0 {
            Priority::Resume
        } else {
            Priority::Scheduled
        }
    }

    fn next_delay(&mut self) -> Duration {
        self.0 = (self.0 * 2).clamp(1, 30);
        Duration::from_secs(self.0)
    }
}

impl Recovery {
    /// Identify the host whose connection limit applies to these attempts.
    #[must_use]
    pub fn new(host: impl Into<Arc<str>>) -> Self {
        Self(host.into())
    }

    /// Admit one terminal handshake. Never repeat a launch.
    pub fn attach<T>(
        &self,
        priority: Priority,
        active: impl Fn() -> bool,
        open: impl FnOnce() -> T,
    ) -> Option<T> {
        scheduler::attempt(
            &self.0,
            Service::Provider(BlockKind::Terminal),
            priority,
            active,
            open,
        )
    }

    pub(crate) fn preview(&self, active: impl FnMut() -> bool) -> Option<scheduler::Permit> {
        scheduler::acquire(
            &self.0,
            Service::Provider(BlockKind::Filesystem),
            Priority::User,
            active,
        )
    }

    /// Open a control connection. Release the slot before using the live stream.
    pub fn probe<T>(
        &self,
        priority: Priority,
        active: impl Fn() -> bool,
        open: impl FnOnce() -> T,
    ) -> Option<T> {
        scheduler::attempt(&self.0, Service::Metadata, priority, active, open)
    }

    /// Retry an existing process only. A retiring remote endpoint can drain for several seconds.
    pub(crate) fn resume<T>(
        &self,
        remote: bool,
        retry_delay: &RetryDelay,
        active: impl Fn() -> bool,
        mut open: impl FnMut() -> Result<T>,
    ) -> Option<T> {
        let delays: &[u64] = if remote {
            &[0, 500, 1500, 2000, 3000]
        } else {
            &[0, 500, 1500]
        };
        for &delay in delays {
            let priority = if delay == 0 {
                Priority::Resume
            } else {
                retry_delay.wait(Duration::from_millis(delay), &active);
                Priority::Scheduled
            };
            if let Ok(attachment) = self.attach(priority, &active, &mut open)? {
                return Some(attachment);
            }
        }
        None
    }

    /// Rebuild the decoder on each connection. Reset backoff only after a complete snapshot.
    pub(crate) fn catalog(
        &self,
        endpoint: &Endpoint,
        retry_delay: &RetryDelay,
        active: impl Fn() -> bool,
        open: impl Fn() -> Result<Subscription>,
        mut send: impl FnMut(Event, Option<Error>) -> bool,
    ) {
        let mut retry = Backoff::default();
        while active() {
            let lease = endpoint.connect();
            let connection = lease.connection();
            if !send(Event::Opening(lease), None) {
                return;
            }
            let Some(feed) = self.probe(retry.priority(), &active, &open) else {
                return;
            };
            let failure = match feed {
                Ok(mut feed) => {
                    retry = Backoff::default();
                    if !send(Event::Bootstrap(connection.clone(), feed.first), None) {
                        return;
                    }
                    loop {
                        match feed
                            .updates
                            .snapshot_until(|| !active() || !endpoint.accepts(&connection))
                        {
                            Ok(update) => {
                                if !send(Event::Update(connection.clone(), update), None) {
                                    return;
                                }
                            }
                            Err(error) => break error,
                        }
                    }
                }
                Err(error) => error,
            };
            if !send(Event::Lost(connection), Some(failure)) {
                return;
            }
            retry_delay.wait(retry.next_delay(), &active);
        }
    }

    /// Retry activity independently while the catalog connection stays live.
    pub fn activity(
        &self,
        active: impl Fn() -> bool,
        open: impl Fn() -> Result<Stream>,
        send: impl Fn(Result<ActivityUpdate>) -> bool,
    ) {
        let mut retry = Backoff::default();
        let read = |retry: &mut Backoff| -> Result<()> {
            let Some(feed) = self.probe(retry.priority(), &active, || -> Result<_> {
                let mut link = open()?;
                let decoder = ActivityDecoder::subscribe(&mut *link.write)?;
                Ok((link, decoder))
            }) else {
                return Ok(());
            };
            let (mut link, mut decoder) = feed?;
            while active() {
                let (op, bytes) = frame::read_frame(&mut *link.read)?;
                match decoder.receive(op, &bytes) {
                    Ok(Some(update)) => {
                        *retry = Backoff::default();
                        if !send(Ok(update)) {
                            break;
                        }
                    }
                    Ok(None) => (),
                    Err(error) => {
                        send(Err(error.into()));
                        break;
                    }
                }
            }
            Ok(())
        };
        while active() {
            let Err(error) = read(&mut retry) else {
                break;
            };
            if !active() || !send(Err(error)) {
                break;
            }
            thread::sleep(retry.next_delay());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canceled_resume_cannot_reopen_a_pane() {
        assert_eq!(
            Recovery::new("test").resume(
                false,
                &RetryDelay::default(),
                || false,
                || -> Result<()> { panic!("canceled") }
            ),
            None
        );
    }
}
