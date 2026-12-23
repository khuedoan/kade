use super::RemoteConnections;
use crate::actions::{Page, Palette};
use crate::window::{self, Desktop};
use gpui::{Context, Task};
use kade_client::connection::hosts::SavedHost;
use kade_protocol::SessionId;
use std::collections::HashSet;

pub(crate) fn search(app: &Desktop, cx: &Context<Desktop>) -> Option<Task<()>> {
    if !app.machines.access.remote() {
        return None;
    }
    let pool =
        RemoteConnections::for_view(app.workspace.view(), cx).map(RemoteConnections::pool)?;
    let mut opened = HashSet::new();
    let mut labels = HashSet::new();
    for (_, app) in app.host_views(cx) {
        if let Some(client) = app.workspace.host().remote_client() {
            opened.insert(client.target_id().clone());
        }
        labels.insert(app.workspace.host_display_name());
    }

    Some(window::with_progress(
        cx,
        move |updates| pool.search_sessions(&opened, labels, updates),
        |app, sessions| {
            if let Some(Page::Sessions(search)) = app
                .overlay
                .palette
                .as_mut()
                .map(|palette| &mut palette.page)
            {
                search.remote.extend(sessions);
            }
        },
        |app, result, cx| {
            if let Some(Palette {
                page: Page::Sessions(_),
                load,
                notice,
                ..
            }) = &mut app.overlay.palette
            {
                *load = None;
                if let Err(error) = result {
                    *notice = Some(error.to_string());
                }
                cx.notify();
            }
        },
    ))
}

pub(crate) fn open(
    app: &mut Desktop,
    saved: &SavedHost,
    session: SessionId,
    cx: &mut Context<Desktop>,
) {
    let Some(pool) =
        RemoteConnections::for_view(app.workspace.view(), cx).map(RemoteConnections::pool)
    else {
        return;
    };
    match pool.reopen(saved) {
        Ok(host) => app
            .machines
            .open(host, saved.label.clone(), Some(session), cx),
        Err(error) => app
            .feedback
            .show(format!("Cannot open {}. {error}", saved.label), cx),
    }
}
