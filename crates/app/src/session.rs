#[cfg(feature = "scene")]
mod simulation;
#[cfg(test)]
mod tests;

#[cfg(feature = "scene")]
pub(crate) use self::simulation::SceneViewer;
#[cfg(test)]
use kade_client::PaneId;
#[cfg(test)]
use kade_client::session::SessionEdit;
#[cfg(any(test, feature = "scene"))]
use kade_client::session::structure::Reply;
#[cfg(test)]
use kade_client::workspace::close::{CloseEvent, UndoRequest};
use kade_client::workspace::work;
#[cfg(test)]
use kade_client::workspace::{CatalogEdit, MoveRequest};
#[cfg(any(test, feature = "scene"))]
use kade_protocol::BlockId;
#[cfg(any(test, feature = "scene"))]
use kade_protocol::BootId;
#[cfg(any(test, feature = "scene"))]
use kade_protocol::ProcessId;
#[cfg(any(test, feature = "scene"))]
use kade_protocol::ProcessRef;

#[cfg(any(test, feature = "scene"))]
fn scene_id(name: &str) -> NonZeroU128 {
    use std::hash::{DefaultHasher, Hash as _, Hasher as _};

    let mut hash = DefaultHasher::new();
    name.hash(&mut hash);
    NonZeroU128::new(u128::from(hash.finish()) + 1).expect("nonzero test ID")
}

#[cfg(test)]
pub(crate) fn test_tab(name: &str) -> WindowId {
    WindowId(scene_id(name))
}

#[cfg(any(test, feature = "scene"))]
pub(crate) fn test_session(name: &str) -> SessionId {
    SessionId(scene_id(name))
}

#[cfg(any(test, feature = "scene"))]
pub(crate) fn scene_process(name: &str) -> ProcessRef {
    let id = scene_id(name);
    ProcessRef {
        boot: TEST_BOOT,
        block: BlockId(id),
        process: ProcessId(id),
    }
}

#[cfg(feature = "scene")]
pub(crate) const MAIN_WINDOW: WindowId = WindowId(NonZeroU128::MAX);
#[cfg(any(test, feature = "scene"))]
pub(crate) const TEST_BOOT: BootId = BootId(NonZeroU128::MIN);
#[cfg(test)]
pub(crate) const NEXT_BOOT: BootId = BootId(NonZeroU128::new(2).unwrap());

#[cfg(all(test, feature = "visual-tests"))]
pub(crate) fn scene_window(id: WindowId, layout: WindowLayout<String>) -> WindowView {
    let layout = layout.map_blocks(|name| scene_process(&name).block);
    WindowView {
        id,
        focus: WindowFocus {
            is_active: true,
            ..WindowFocus::new(layout.blocks[0])
        },
        layout,
        session: None,
    }
}

/// The fields that every host catalog contains.
#[cfg(any(test, feature = "scene"))]
pub(crate) fn catalog(
    epoch: BootId,
    revision: u64,
    panes: &serde_json::Value,
) -> serde_json::Value {
    use kade_protocol::api::discovery::WORKSPACE_PROTOCOL;

    let mut panes = panes.clone();
    for pane in panes.as_array_mut().expect("catalog panes") {
        let address = scene_process(pane["name"].as_str().expect("terminal name"));
        pane["block_id"] = serde_json::json!(address.block);
        pane["process_id"] = serde_json::json!(address.process);
    }
    serde_json::json!({
        "protocol": WORKSPACE_PROTOCOL,
        "epoch": epoch, "revision": revision, "terminals": panes, "sessions": [], "windows": [],
        "host_build": {"version": "test"}, "split_policy": "auto_balance", "undo_seconds": 60,
    })
}

#[cfg(test)]
use crate::connection::Host;
use crate::workspace::TabEdit;
use async_channel::Sender;
#[cfg(test)]
use kade_client::Result;
#[cfg(test)]
use kade_client::block::label::Rename;
use kade_client::terminal::viewer::Message;
pub(crate) use kade_client::terminal::viewer::{
    Event as PaneEvent, INPUT_CAPACITY, InputSender, KEY_EVENT_CAPACITY, Viewer,
};
#[cfg(any(test, feature = "scene"))]
use kade_protocol::SessionId;
#[cfg(any(test, feature = "scene"))]
use kade_protocol::WindowId;
use kade_protocol::api::catalog::CatalogVersion;
#[cfg(test)]
use kade_protocol::api::catalog::RestoreReceipt;
#[cfg(all(test, feature = "visual-tests"))]
use kade_protocol::api::catalog::WorkspaceSnapshot;
#[cfg(test)]
use kade_protocol::api::session::SessionView;
#[cfg(all(test, feature = "visual-tests"))]
use kade_protocol::api::window::{WindowFocus, WindowLayout, WindowView};
#[cfg(any(test, feature = "scene"))]
use std::num::NonZeroU128;
use std::sync::Arc;
use std::thread;

pub(crate) enum Event {
    #[cfg(all(test, feature = "visual-tests"))]
    Catalog(WorkspaceSnapshot),
    #[cfg(all(test, feature = "visual-tests"))]
    CatalogUnavailable,

    Mutation(work::Reply),
    TabEdit(Arc<TabEdit>, work::Reply),
    TabRevision(Arc<TabEdit>, Option<CatalogVersion>),

    #[cfg(test)]
    SessionSaved {
        request: SessionEdit,
        result: Result<SessionView>,
    },
    #[cfg(test)]
    PaneMoved(MoveRequest, Result<CatalogVersion>),
    #[cfg(test)]
    PaneRenamed(PaneId, Rename, Result<CatalogVersion>),
    #[cfg(any(test, feature = "scene"))]
    Structure(Reply),
    #[cfg(test)]
    Close(BootId, Result<CloseEvent>),
    #[cfg(test)]
    UndoFinished(Arc<UndoRequest>, Result<RestoreReceipt>),
    #[cfg(test)]
    CatalogRejected(CatalogEdit, kade_client::Error),

    Pane(Viewer, PaneEvent),
}

impl From<Message> for Event {
    fn from(message: Message) -> Self {
        match message {
            Message::Pane(viewer, event) => Self::Pane(viewer, event),
            Message::Mutation(reply) => Self::Mutation(reply),
        }
    }
}

impl Event {
    fn notify(self, events: &Sender<Self>) {
        drop(events.send_blocking(self));
    }

    pub(crate) fn spawn(events: Sender<Self>, work: impl FnOnce() -> Self + Send + 'static) {
        thread::spawn(move || work().notify(&events));
    }
}

pub(crate) fn start(work: work::Work, events: Sender<Event>) {
    Event::spawn(events, move || Event::Mutation(work.run()));
}

#[cfg(all(test, feature = "visual-tests"))]
pub(crate) fn refused(message: &str) -> kade_client::Error {
    use kade_protocol::{ErrorCode, Rejection};
    Rejection::decode(&ErrorCode::Rejected.encode(message))
        .expect("encoded rejection")
        .into()
}
