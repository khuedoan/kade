use super::TabMark;
use crate::blocks::preview::FileAction;
use crate::hosts::HostViewId;
use crate::sidebar::filter::Choice;
use gpui::EntityId;
use kade_client::PaneId;
use kade_client::connection::PeerId;
use kade_client::connection::hosts::{HostKey, SavedHost};
use kade_client::update::Pending as PendingUpdate;
use kade_client::workspace::SessionSave;
use kade_config::commands::{Builtin, Direction, Invocation};
use kade_protocol::api::window::PanePercent;
use kade_protocol::tunnel::Target as ForwardTarget;
use kade_protocol::{BlockId, ProcessRef, SessionId, WindowId};
use kade_terminal::{ScrollbackAmount, ScrollbackEdge};
use std::num::NonZeroU16;
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum PaneTarget {
    Attached(PaneId),
    Host(ProcessRef),
    View {
        host: HostViewId,
        pane: PaneId,
    },
    Activity {
        host: HostViewId,
        address: ProcessRef,
    },
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum SessionTabs {
    Active(WindowId),
    Marked(Vec<WindowId>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionMenuAction {
    NewTab,
    Rename,
    ShowOnly,
    ShowAll,
    Earlier,
    Later,
    #[cfg(target_os = "macos")]
    CopyLink,
    Remove,
    Close,
}

impl SessionMenuAction {
    pub(crate) const fn command(self, id: SessionId) -> Command {
        match self {
            Self::NewTab => Command::NewSessionTab(id),
            Self::Rename => Command::EditSession(id),
            Self::ShowOnly => Command::BrowseSession(id),
            Self::ShowAll => Command::ShowAllTabs,
            Self::Earlier => Command::OrderSession(id, -1),
            Self::Later => Command::OrderSession(id, 1),
            #[cfg(target_os = "macos")]
            Self::CopyLink => Command::CopySessionLink(id),
            Self::Remove => Command::DeleteSession(id),
            Self::Close => Command::CloseListedSession(id),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum TabAction {
    Rename,
    MoveToSession,
    Mark(TabMark),
    Close,
}

impl TabAction {
    pub(crate) fn command(self, id: WindowId) -> Command {
        match self {
            Self::Rename => Command::OpenTabRename(id),
            Self::MoveToSession => Command::PickTabSession(SessionTabs::Marked(vec![id])),
            Self::Mark(mark) => Command::MarkTab(id, mark),
            Self::Close => Command::CloseListedTab(id),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardAction {
    SelectAll,
    Copy,
    Paste,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SharedAction {
    UseHome,
    ShareHost,
}

#[derive(Clone)]
pub(crate) struct Service {
    pub port: NonZeroU16,
    pub label: String,
    pub owner: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DirectoryAction {
    OpenTab,
    Insert(PaneId),
    Copy,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum ForwardAction {
    Open,
    Session(SessionId),
    StopAbandoned,

    Start(ForwardTarget),
    Inspect(ForwardTarget),
    Copy(ForwardTarget),
    Stop(ForwardTarget),
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum ScrollAction {
    By(ScrollbackAmount),
    Edge(ScrollbackEdge),
    Prompt { older: bool },
}

#[derive(Clone, PartialEq)]
pub(crate) enum Command {
    Action(Builtin),
    CopyHostKey,
    PairDevice,
    CopyInvitation,
    Devices,

    ConfirmRevoke(PeerId),
    RevokeDevice(PeerId),
    ShowPaneActions,
    FilePaneAction(PaneId, EntityId, FileAction),
    CustomAction(String),
    AnswerPrompt(usize),
    AnswerServerUpdate(Option<PendingUpdate>),

    SetPaneLabel(PaneId, Option<String>),

    MarkTab(WindowId, TabMark),
    SidebarOption(Choice<HostViewId>),

    BrowseDirectory(DirectoryAction, String),
    PastePath(PaneId, String),
    CopyPath(String),

    OpenPort(PaneId, NonZeroU16),

    NewInDirectory(String),

    SaveHostFile(Arc<str>),
    PreviewHostFile(Arc<str>),

    ForwardPort(ForwardAction),

    SubmitHostAddress,
    OpenSavedHost(HostKey),
    RemoveSavedHost(HostKey),

    Scroll(ScrollAction),

    EditSession(SessionId),
    SaveSession(SessionSave),
    CloseListedSession(SessionId),

    BrowseSession(SessionId),
    #[cfg(target_os = "macos")]
    CopySessionLink(SessionId),
    BrowseHostSession {
        host: HostViewId,
        session: SessionId,
    },
    BrowseRemoteSession {
        host: Arc<SavedHost>,
        session: SessionId,
    },

    ShowAllTabs,
    DeleteSession(SessionId),
    OrderSession(SessionId, isize),

    PickTabSession(SessionTabs),
    AssignTabSession(SessionTabs, Option<SessionId>),

    NewSessionTab(SessionId),
    OpenTabRename(WindowId),
    CloseListedTab(WindowId),
    CloseBlock(BlockId),
    ResizePane(Direction, PanePercent),

    OpenTab(WindowId),
    JumpToTab(usize),

    MovePane {
        source: PaneId,
        target: WindowId,
    },

    OpenHostTab {
        host: HostViewId,
        target: WindowId,
    },
    OtherHostSession {
        host: HostViewId,
        target: SessionId,
        action: SessionMenuAction,
    },
    OtherHostTab {
        host: HostViewId,
        target: WindowId,
        action: TabAction,
    },

    SetTabName(WindowId, Option<String>),

    FocusPane(PaneTarget),
    MovePaneToIndex(usize),
}

impl Command {
    pub(crate) fn sidebar_toggle(self) -> Self {
        if let Self::SidebarOption(Choice::Only(id)) = self {
            Self::SidebarOption(Choice::Toggle(id))
        } else {
            self
        }
    }
}

impl From<Builtin> for Command {
    fn from(action: Builtin) -> Self {
        Self::Action(action)
    }
}

impl From<Invocation> for Command {
    fn from(command: Invocation) -> Self {
        match command {
            Invocation::Builtin(action) => Self::Action(action),
            Invocation::SelectSession(id) => Self::BrowseSession(id),
            Invocation::SelectWindow(id) => Self::OpenTab(id),
            Invocation::CloseBlock(id) => Self::CloseBlock(id),
            Invocation::Resize(edge, ratio) => Self::ResizePane(edge, ratio),
            Invocation::ScrollBy(amount) => Self::Scroll(ScrollAction::By(amount)),
            Invocation::MoveToWindowAt(index) => Self::MovePaneToIndex(index),
            Invocation::WindowAt(index) => Self::JumpToTab(index),
        }
    }
}
