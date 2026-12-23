mod pending;

pub(crate) use self::pending::{PendingEvent, PendingInput};
use crate::components::query_field::FieldOwner as _;
use kade_client::{PaneBinding, PaneId};
use kade_protocol::SessionId;

pub(crate) struct ClosingPane {
    pub(crate) origin: Option<PaneId>,
    pub(crate) session: Option<SessionId>,
    pub(crate) destination: Option<PaneBinding>,
    pub(crate) input: PendingInput,
}
