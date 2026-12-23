use anyhow::{Context as _, Result, bail, ensure};
use gpui::{App, ClipboardItem, Context, Task};
use kade_client::forwarding::TcpForward;
use kade_protocol::tunnel::Target;
use kade_protocol::{BlockId, SessionId};
use std::collections::BTreeMap;

pub(super) type Forwards = BTreeMap<Target, Forward>;

pub(super) struct Forward {
    tunnel: TcpForward,
    expiry: Option<Task<()>>,

    title: String,
    address: String,
    session: Option<SessionId>,
    block: Option<BlockId>,
}
