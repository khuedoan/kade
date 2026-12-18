use super::{Published, Sessions};
use crate::{Error, Result};
use kade_protocol::{SessionId, WindowId};
use std::convert::Infallible;
use std::time::Instant;

enum Resource {
    Tab(WindowId),
    Session(SessionId),
}

pub(super) struct CloseWaiter {
    resource: Resource,
    closed: flume::Sender<Infallible>,
}

impl Published {
    fn watch_close(&mut self, resource: Resource) -> flume::Receiver<Infallible> {
        let (closed, receiver) = flume::bounded(0);
        self.close_waiters
            .retain(|waiter| !waiter.closed.is_disconnected());
        self.close_waiters.push(CloseWaiter { resource, closed });
        receiver
    }

    pub(super) fn complete_close_waiters(&mut self) {
        self.close_waiters.retain(|waiter| {
            if waiter.closed.is_disconnected() {
                return false;
            }

            match &waiter.resource {
                Resource::Tab(id) => self.current.directory.window(*id).is_some(),
                Resource::Session(id) => self.current.directory.session(*id).is_some(),
            }
        });
    }
}

impl Sessions {
    pub(crate) fn watch_undo(&self) {
        let changed = &self.storage.changed;
        let mut published = self.published();
        while self.check_running().is_ok() {
            let Some(deadline) = published.current.next_undo_deadline() else {
                published = changed.wait(published).expect("wait for a close");
                continue;
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                drop(published);
                self.reap_closed_windows();
                published = self.published();
            } else {
                (published, _) = changed
                    .wait_timeout(published, remaining)
                    .expect("wait for an Undo deadline");
            }
        }
        drop(published);
    }

    pub(in crate::session) fn watch_window_closed(
        &self,
        id: WindowId,
    ) -> Result<flume::Receiver<Infallible>> {
        let mut published = self.published();
        if published.current.directory.window(id).is_none() {
            return Err(Error::Missing("host tab"));
        }
        Ok(published.watch_close(Resource::Tab(id)))
    }

    pub(in crate::session) fn watch_session_closed(
        &self,
        id: SessionId,
    ) -> Result<flume::Receiver<Infallible>> {
        let mut published = self.published();
        published.current.check_session(Some(id))?;
        Ok(published.watch_close(Resource::Session(id)))
    }
}
