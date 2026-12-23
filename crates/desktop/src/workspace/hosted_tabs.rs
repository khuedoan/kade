use super::MAX_LOCAL_TABS;
use kade_client::{PaneBinding, PaneId};
use kade_protocol::{BlockId, ProcessRef};

enum Member {
    Attached(PaneId),
    New {
        name: String,
        title: String,
        process: ProcessRef,
    },
}

#[derive(Clone, Copy)]
pub(super) enum LayoutFocus {
    FollowHost,
    Preserve,
}
