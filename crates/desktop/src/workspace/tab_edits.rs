use super::WorkspaceView;
use kade_client::Endpoint;
use kade_client::host::{Event as HostEvent, Host, HostSnapshot};
use kade_client::session::SessionSnapshot;
use kade_client::session::structure::Rejection;
use kade_client::workspace::{CatalogEdit, TabPosition, Workspace};
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::window::{MAX_HOSTED_WINDOWS, WindowView, move_windows};
use kade_protocol::{SessionId, WindowId};
use std::collections::VecDeque;
use std::sync::Arc;

pub(crate) enum TabEdit {
    Move {
        session: Option<SessionId>,
        selection: Vec<WindowId>,
        position: TabPosition,
    },
    Rename {
        session: Option<SessionId>,
        tab: WindowId,
        name: Option<String>,
    },
}

impl TabEdit {
    fn changed(&self, old: &Workspace, next: &HostSnapshot) -> bool {
        match self {
            Self::Move { session, .. } => {
                let prior = old.workspace().and_then(|host| host.session(*session));
                let Some((before, after)) = prior.zip(next.session(*session)) else {
                    return true;
                };
                survivors(before, after).ne(survivors(after, before))
            }
            Self::Rename { tab, .. } => old
                .tab(*tab)
                .zip(next.tabs().iter().find(|entry| entry.id == *tab))
                .is_none_or(|(old, new)| {
                    old.layout.name != new.layout.name
                        || old.layout.automatic_name != new.layout.automatic_name
                }),
        }
    }

    fn request(&self, catalog: &Workspace) -> Result<Option<CatalogEdit>, Rejection> {
        match self {
            Self::Move {
                session,
                selection,
                position,
            } => {
                let first = selection.first().and_then(|&id| catalog.live_window(id));
                if first.is_none_or(|entry| entry.session != *session) {
                    return Err(Rejection::TabChanged);
                }
                catalog.move_tabs(selection.clone(), *position)
            }
            Self::Rename { session, tab, name } => {
                let current = &catalog
                    .live_window(*tab)
                    .filter(|entry| entry.session == *session)
                    .ok_or(Rejection::TabChanged)?
                    .layout;
                if current.automatic_name == name.is_none()
                    && name.as_ref().is_none_or(|value| current.name == *value)
                {
                    return Ok(None);
                }
                catalog.tab_title(*tab, name.clone()).map(Some)
            }
        }
    }
}

fn survivors<'a>(
    source: &'a SessionSnapshot,
    other: &'a SessionSnapshot,
) -> impl Iterator<Item = WindowId> + 'a {
    source
        .windows()
        .iter()
        .map(|entry| entry.id)
        .filter(|&id| other.window(id).is_some())
}

#[derive(Default)]
enum Phase {
    #[default]
    Ready,
    Sending(CatalogVersion),
    AwaitReply(Arc<TabEdit>),
    AwaitCatalog(CatalogVersion),
    Checking(CatalogVersion),
    AwaitRevision(CatalogVersion),
    #[cfg(feature = "scene")]
    Simulated,
}

fn tab_revision(host: &Host) -> Option<CatalogVersion> {
    let mut lease = None;
    let mut version = None;
    host.watch_catalog(
        &Endpoint::default(),
        || false,
        |event| match event {
            HostEvent::Opening(attempt) => {
                lease = Some(attempt);
                true
            }
            HostEvent::Bootstrap(connection, snapshot) => {
                if lease
                    .as_ref()
                    .is_some_and(|active| active.connection() == connection)
                {
                    version = Some(snapshot.catalog.version);
                }
                false
            }
            _ => false,
        },
    );
    version
}

#[derive(Default)]
pub(super) struct TabEdits {
    pending: VecDeque<Arc<TabEdit>>,
    phase: Phase,
}

impl TabEdits {
    pub(super) fn changed(&self, catalog: &Workspace, next: &HostSnapshot) -> bool {
        match self.phase {
            Phase::Sending(_) | Phase::AwaitCatalog(_) => (),
            #[cfg(feature = "scene")]
            Phase::Simulated => (),
            _ => return false,
        }
        self.pending
            .front()
            .is_some_and(|edit| edit.changed(catalog, next))
    }

    fn is_head(&self, edit: &Arc<TabEdit>) -> bool {
        self.pending
            .front()
            .is_some_and(|head| Arc::ptr_eq(head, edit))
    }

    pub(super) fn order<'a>(
        &self,
        tabs: &'a [WindowView],
    ) -> impl Iterator<Item = &'a WindowView> + Clone {
        let mut hosted = tabs.iter();
        let mut projected = Vec::new();
        for edit in &self.pending {
            let TabEdit::Move {
                selection,
                position,
                ..
            } = edit.as_ref()
            else {
                continue;
            };
            projected.extend(hosted.by_ref());
            let (target, offset) = match position {
                TabPosition::Before(id) => (id, 0),
                TabPosition::After(id) => (id, 1),
            };
            let index = projected
                .iter()
                .position(|tab| tab.id == *target)
                .expect("live target");
            let selected: Vec<_> = projected
                .iter()
                .enumerate()
                .filter_map(|(index, tab)| selection.contains(&tab.id).then_some(index))
                .collect();
            let before = (index + offset..projected.len()).find(|i| !selected.contains(i));
            move_windows(&mut projected, &selected, before).expect("admitted tab move");
        }
        hosted.chain(projected)
    }
}

impl WorkspaceView {
    pub(crate) fn displayed_tabs(&self) -> impl Iterator<Item = &WindowView> + Clone {
        self.tab_edits.order(self.catalog.tabs())
    }
}
