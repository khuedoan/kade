//! Session subscribers receive complete revisions without subscribing to terminal content.

use crate::session::SessionSnapshot;
use std::sync::Arc;
use tokio::sync::watch;

type Revision = Option<Arc<SessionSnapshot>>;

/// Interest in one session. Dropping the last receiver releases the subscription.
pub struct SessionFeed(watch::Receiver<Revision>);

impl SessionFeed {
    pub(crate) const fn new(receiver: watch::Receiver<Revision>) -> Self {
        Self(receiver)
    }

    /// Read the latest session, or none when the host is disconnected or the session closed.
    #[must_use]
    pub fn current(&self) -> Option<Arc<SessionSnapshot>> {
        self.0.has_changed().ok()?;
        self.0.borrow().as_ref().map(Arc::clone)
    }

    /// Wait for a change in this session. Return false when the hub removes its server.
    pub async fn changed(&mut self) -> bool {
        self.0.changed().await.is_ok()
    }
}
