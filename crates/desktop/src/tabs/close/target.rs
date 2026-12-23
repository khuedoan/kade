use kade_client::session::structure::{PaneClose, Rejection};
use kade_client::workspace::close::TabClose;
use kade_protocol::{BlockId, BootId, ProcessRef, SessionId, WindowId};
use std::collections::BTreeSet;

const CHANGED: &str = "The host or selection changed. Review the selection again.";

pub(crate) struct CloseRequest {
    host: String,
    run: BootId,
    target: Target,
    pub(super) name: String,
}

enum Target {
    Tabs {
        active: WindowId,
        tabs: Vec<TabClose>,
    },
    Panes {
        tab: WindowId,
        session: Option<SessionId>,
        panes: Vec<PaneClose>,
    },
    Session {
        id: SessionId,
        focus: Option<BlockId>,
        contents: SessionContents,
    },
}

#[derive(PartialEq, Eq)]
struct SessionContents {
    windows: BTreeSet<WindowId>,
    terminals: Vec<(ProcessRef, Option<WindowId>)>,
    services: BTreeSet<BlockId>,
}
