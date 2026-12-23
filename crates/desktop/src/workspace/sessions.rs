use crate::window::input::{InputState, PendingEvent, PendingInput};
use kade_protocol::api::session::SessionView;
use kade_protocol::{SessionId, WindowId};

#[derive(Clone, Copy)]
pub(crate) struct SessionOrder {
    id: SessionId,
    before: Option<SessionId>,
}

type SessionReply = async_channel::Sender<Result<SessionView, String>>;

pub(super) struct OpeningSession {
    input: PendingInput,
    reply: Option<SessionReply>,
}
