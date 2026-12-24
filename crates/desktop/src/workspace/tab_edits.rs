use super::WorkspaceView;
use crate::components::feedback::Feedback;
use crate::session::Event;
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

    pub(crate) fn tab_title<'a>(
        &'a self,
        id: WindowId,
        confirmed: &'a str,
        automatic: bool,
    ) -> (&'a str, bool) {
        for edit in self.tab_edits.pending.iter().rev() {
            if let TabEdit::Rename { tab, name, .. } = edit.as_ref()
                && *tab == id
            {
                return (name.as_deref().unwrap_or(confirmed), name.is_none());
            }
        }
        (confirmed, automatic)
    }

    #[cfg(all(test, feature = "visual-tests"))]
    pub(crate) fn hold_tab_reply(&mut self) -> Arc<TabEdit> {
        let edit = self.tab_edits.pending.front().expect("pending scene edit");
        self.tab_edits.phase = Phase::Sending(*self.catalog.live_version().expect("live scene"));
        Arc::clone(edit)
    }

    pub(crate) fn edit_tab(&mut self, feedback: &mut Feedback, edit: TabEdit) {
        if self.tab_edits.pending.len() >= MAX_HOSTED_WINDOWS {
            feedback.defer_host_error(Rejection::Full.to_string());
            return;
        }
        let idle = matches!(self.tab_edits.phase, Phase::Ready);
        if !idle && let Err(error) = edit.request(&self.catalog) {
            feedback.defer_host_error(error.to_string());
            return;
        }
        self.tab_edits.pending.push_back(Arc::new(edit));
        if idle {
            self.reconcile_tab_edits(feedback);
        }
        self.restore_host_tab_order();
    }

    pub(super) fn observe_tab_edits(&mut self, feedback: &mut Feedback, changed: bool) {
        let blocked =
            self.tab_edits
                .pending
                .iter()
                .enumerate()
                .find_map(|(index, edit)| match edit.request(&self.catalog) {
                    Err(_) => Some(index),
                    Ok(Some(_)) if index == 0 && changed => Some(index),
                    _ => None,
                });
        if let Some(index) = blocked {
            feedback.defer_host_error(Rejection::TabChanged.to_string());
            self.tab_edits.pending.truncate(index);
        }
        self.reconcile_tab_edits(feedback);
    }

    fn reconcile_tab_edits(&mut self, feedback: &mut Feedback) {
        if let Err(error) = self.advance_tab_edits() {
            feedback.defer_host_error(error.to_string());
            self.tab_edits = TabEdits::default();
        }
    }

    fn advance_tab_edits(&mut self) -> Result<(), Rejection> {
        let edits = &mut self.tab_edits;
        if matches!(edits.phase, Phase::AwaitReply(_)) {
            return Ok(());
        }
        while let Some(edit) = edits.pending.front() {
            let current = *self.catalog.live_version().ok_or(Rejection::Disconnected)?;
            let request = match edits.phase {
                Phase::Checking(_) => return Ok(()),
                Phase::AwaitRevision(at) if !current.observes(&at) => return Ok(()),
                Phase::AwaitRevision(_) => None,
                _ => edit.request(&self.catalog)?,
            };
            let Some(request) = request else {
                let applied = edits.pending.pop_front().expect("confirmed edit");
                if matches!(edits.phase, Phase::Sending(_)) {
                    edits.phase = Phase::AwaitReply(applied);
                    return Ok(());
                }
                edits.phase = Phase::Ready;
                continue;
            };
            if let Phase::AwaitCatalog(sent) = edits.phase
                && current != sent
            {
                edits.phase = Phase::Checking(current);
                if self.view.native_io() {
                    let host = self.host.clone();
                    let edit = Arc::clone(edit);
                    Event::spawn(self.events.clone(), move || {
                        Event::TabRevision(edit, tab_revision(&host))
                    });
                }
            }
            if !matches!(edits.phase, Phase::Ready) {
                return Ok(());
            }

            #[cfg(feature = "scene")]
            if let super::View::Scene(services) = &mut self.view {
                services.edit = Some(request);
                edits.phase = Phase::Simulated;
                return Ok(());
            }
            let work = self.catalog.catalog_work(&self.host, request)?;
            let edit = Arc::clone(edit);
            edits.phase = Phase::Sending(current);
            Event::spawn(self.events.clone(), move || {
                Event::TabEdit(edit, work.run())
            });
            return Ok(());
        }
        edits.phase = Phase::Ready;
        Ok(())
    }

    pub(crate) fn finish_tab_edit(
        &mut self,
        feedback: &mut Feedback,
        edit: &Arc<TabEdit>,
        result: kade_client::Result<()>,
    ) {
        let next = match &self.tab_edits.phase {
            Phase::AwaitReply(applied) if Arc::ptr_eq(applied, edit) => Phase::Ready,
            Phase::Sending(sent) if self.tab_edits.is_head(edit) => Phase::AwaitCatalog(*sent),
            _ => return,
        };
        match result {
            Ok(()) => {
                self.tab_edits.phase = next;
                self.reconcile_tab_edits(feedback);
            }
            Err(error) => {
                self.tab_edits = TabEdits::default();
                feedback.defer_host_error(error.to_string());
            }
        }
        self.restore_host_tab_order();
    }

    pub(crate) fn finish_tab_revision(
        &mut self,
        feedback: &mut Feedback,
        edit: &Arc<TabEdit>,
        version: Option<CatalogVersion>,
    ) {
        let Phase::Checking(observed) = self.tab_edits.phase else {
            return;
        };
        if !self.tab_edits.is_head(edit) {
            return;
        }
        if let Some(version) = version.filter(|version| version.observes(&observed)) {
            self.tab_edits.phase = Phase::AwaitRevision(version);
            self.reconcile_tab_edits(feedback);
        } else {
            self.tab_edits = TabEdits::default();
            feedback.defer_host_error(
                "Could not confirm the tab change. Check the tab order and names.",
            );
        }
        self.restore_host_tab_order();
    }
}
