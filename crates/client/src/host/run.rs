use super::order::Order;
use crate::workspace::History;
use kade_protocol::ClientId;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

#[derive(Default)]
pub(crate) struct ServerRun {
    pub(crate) client: OnceLock<ClientId>,
    pub(crate) order: Arc<Order>,
    undo: Mutex<History>,
}

impl ServerRun {
    pub(crate) fn history(&self) -> MutexGuard<'_, History> {
        self.undo.lock().expect("client Undo state")
    }
}
