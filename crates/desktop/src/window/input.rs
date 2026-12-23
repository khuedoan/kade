mod pending;
mod startup;

pub(crate) use self::pending::{PendingEvent, PendingInput};
use self::startup::StartupInput;
use crate::blocks::terminal::copy_mode::CopyMode;
use crate::blocks::terminal::ime::Composition;
use crate::blocks::terminal::insert::{Insertion, PendingInsert, PendingPaste};
use crate::components::query_field::FieldOwner as _;
use crate::window::pointer::{LinkPress, Press};
use kade_client::{PaneBinding, PaneId};
use kade_protocol::SessionId;
use std::collections::{BTreeMap, HashSet};

pub(crate) struct ClosingPane {
    pub(crate) origin: Option<PaneId>,
    pub(crate) session: Option<SessionId>,
    pub(crate) destination: Option<PaneBinding>,
    pub(crate) input: PendingInput,
}

#[derive(Default)]
pub(crate) struct KeyboardState {
    startup: StartupInput,
    pub(crate) closing: Option<ClosingPane>,
    pub(super) held_keys: HeldKeys,
    pub(crate) composition: Option<Composition>,
    pub(crate) copy_mode: Option<CopyMode>,
    pub(crate) pending_insert: Option<PendingInsert>,
    pub(crate) pending_paste: Option<PendingPaste>,
}

#[derive(Default)]
pub(crate) struct PointerState {
    pub(super) presses: [Option<Press>; 3],
    pub(crate) pending_link: Option<LinkPress>,
    pub(crate) hovered_pane: Option<PaneId>,
}

#[derive(Clone, Copy)]
enum KeyOwner {
    CloseReview,
    FileDialog,
    Overview,
    Copy,
    CopyFind,
    Find,
    Palette,
    Panel,
    Sidebar,
    File(PaneId),
}

#[derive(Default)]
pub(super) struct HeldKeys {
    owners: BTreeMap<String, PaneId>,
    suppressed: HashSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Release {
    Pane(PaneId),
    Pending,
    Ignore,
}
