use super::RemoteConnections;
use crate::actions::SharedAction;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::Context;
use kade_client::connection::hosts::Share;
use std::sync::Arc;

impl WorkspaceView {
    pub(crate) fn shared_action(&self, action: SharedAction, cx: &Context<Desktop>) {
        use anyhow::Context as _;
        use gpui::AppContext as _;

        let current = self.host().remote_client().map(Arc::clone);
        let name = self.host_display_name();
        let Some(pool) = RemoteConnections::for_view(self.view(), cx).map(RemoteConnections::pool)
        else {
            return;
        };

        let task = match action {
            SharedAction::UseHome => cx.background_spawn(async move {
                let current = current.context("Connect to an Iroh host first")?;
                current.choose_home()?;
                Ok::<_, anyhow::Error>("Home host saved")
            }),
            SharedAction::ShareHost => cx.background_spawn(async move {
                let current = current.context("Connect to an Iroh host first")?;
                let message = match pool.share_host(&current, name)? {
                    Share::Synced => "Host shared",
                    Share::Pending(_) => "Host saved. Sync pending.",
                };
                Ok(message)
            }),
        };

        Desktop::on_ready(cx, task, |app, result, cx| {
            let message = result.map_or_else(|error| error.to_string(), str::to_owned);
            app.feedback.show(message, cx);
        })
        .detach();
    }
}
