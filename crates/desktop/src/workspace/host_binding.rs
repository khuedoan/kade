use super::WorkspaceView;
use crate::components::feedback::Feedback;
use crate::connection::Host;
use crate::hosts::{Feed, RemoteConnections};
#[cfg(feature = "scene")]
use crate::scene::Paints;
use crate::session;
#[cfg(feature = "scene")]
use crate::session::Event;
use gpui::{App, Entity};
use kade_client::host::HostActivity;
use kade_client::session::structure::Rejection;
use kade_client::workspace::CatalogEdit;
use kade_client::workspace::work::Work;
#[cfg(feature = "scene")]
use kade_protocol::api::window::WindowView;
use std::sync::Arc;

impl WorkspaceView {
    pub(crate) const fn host(&self) -> &Host {
        &self.host
    }

    pub(crate) const fn feed(&self) -> Option<&Entity<Feed>> {
        self.feed.as_ref()
    }

    pub(crate) fn adopt_host(&mut self, feed: &Entity<Feed>, cx: &App) -> bool {
        if self.feed.as_ref() != Some(feed) {
            return false;
        }
        let Some(host) = feed.read(cx).replacement_for(&self.host) else {
            return false;
        };

        self.host = host;
        true
    }

    pub(crate) const fn has_reported_host_name(&self) -> bool {
        self.host_name.is_some()
    }

    pub(crate) fn record_host_name(&mut self, name: String, cx: &App) {
        if self.host_name.as_ref() == Some(&name) {
            return;
        }

        self.host_name = Some(name);
        self.remember_host_name(cx);
    }

    pub(crate) fn remember_host_name(&self, cx: &App) {
        if let Some(name) = self.host_name.as_deref() {
            RemoteConnections::remember_host_name(&self.view, &self.host, name, cx);
        }
    }

    pub(crate) const fn host_activity(&self) -> &Arc<HostActivity> {
        &self.host_activity
    }

    pub(crate) fn record_host_activity(&mut self, activity: Arc<HostActivity>) {
        self.host_activity = activity;
    }

    pub(crate) fn close_event_stream(&self) {
        self.events.close();
    }

    #[cfg(feature = "scene")]
    pub(crate) fn scene_event_sender(&self) -> async_channel::Sender<Event> {
        self.events.clone()
    }

    #[cfg_attr(
        not(feature = "scene"),
        expect(
            clippy::needless_pass_by_ref_mut,
            reason = "A scene records the edit instead of sending it"
        )
    )]
    pub(crate) fn update_tab(
        &mut self,
        feedback: &mut Feedback,
        edit: Result<CatalogEdit, Rejection>,
    ) {
        match edit {
            Ok(change) => {
                #[cfg(feature = "scene")]
                if let super::View::Scene(services) = &mut self.view {
                    services.edit = Some(change);
                    return;
                }
                match self.catalog.catalog_work(self.host(), change) {
                    Ok(work) => self.start(work),
                    Err(error) => feedback.defer_host_error(error.to_string()),
                }
            }
            Err(error) => feedback.defer_host_error(error.to_string()),
        }
    }

    pub(crate) fn start(&self, work: Work) {
        if self.view.native_io() {
            session::start(work, self.events.clone());
        }
    }
}

impl Drop for WorkspaceView {
    fn drop(&mut self) {
        self.close_event_stream();
    }
}

#[cfg(feature = "scene")]
impl WorkspaceView {
    pub(crate) const fn take_scene_edit(&mut self) -> Option<CatalogEdit> {
        match &mut self.view {
            super::View::Scene(services) => services.edit.take(),
            _ => None,
        }
    }

    pub(crate) fn take_scene_move(&mut self, tabs: &mut Vec<WindowView>) -> bool {
        self.take_scene_edit()
            .is_some_and(|edit| edit.simulate_move(tabs))
    }

    pub(crate) fn replace_scene_paints(&mut self, paints: Paints) {
        if let super::View::Scene(services) = &mut self.view {
            services.paints = paints;
        }
    }
}
