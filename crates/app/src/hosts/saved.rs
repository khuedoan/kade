use crate::hosts::HostViewId;
mod directory;

pub(super) use directory::Directory;

use super::{Machines, RemoteConnections, RemoteView};
use crate::actions::{
    Command, CommandSearch, Confirmation, HostAction, Page, Palette, PaletteItems, forget_scope,
};
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::window::{Desktop, update_if_alive};
use crate::workspace::WorkspaceView;
use gpui::{Context, Window};
use kade_client::connection::hosts::{HostKey, SavedHost};
use kade_client::connection::{Access, ConnectHost};

pub(crate) enum SavedPage {
    Commands(CommandSearch),
    Picker(HostAction),
    AfterForget { action: HostAction, key: HostKey },
}

pub(crate) fn show(app: &mut Desktop, request: SavedPage, cx: &Context<Desktop>) {
    let (page, forget) = match request {
        SavedPage::Commands(search) => (Page::Commands(search), None),
        SavedPage::Picker(action) => (Page::Hosts(action, Vec::new()), None),
        SavedPage::AfterForget { action, key } => (Page::Hosts(action, Vec::new()), Some(key)),
    };

    let picker = matches!(page, Page::Hosts(..));
    let mut palette = Palette::new(page);
    if let Some(remote) = RemoteConnections::for_view(app.workspace.view(), cx) {
        let replies = remote.load_saved_hosts(forget, picker, cx);
        palette.notice = picker.then(|| "Loading machines…".into());
        palette.load = Some(cx.spawn(async move |view, cx| {
            let mut loading = picker;
            while let Ok(result) = replies.recv().await {
                update_if_alive(&view, cx, |app, cx| {
                    if let Some(palette) = &mut app.overlay.palette {
                        if loading {
                            palette.notice = None;
                            loading = false;
                        }
                        palette.update_saved_hosts(result);
                        cx.notify();
                    }
                });
            }
        }));
    }

    app.overlay
        .open_palette(&mut app.workspace, &mut app.input, palette);
}

impl Machines {
    pub(crate) fn open_saved_host(
        &self,
        workspace: &mut WorkspaceView,
        overlay: &mut Overlay,
        input: &mut InputState,
        host: SavedHost,
        w: &Window,
        cx: &mut Context<Desktop>,
    ) {
        if let Some(RemoteView::Open(id)) = self.remote_view(host.key.id(), workspace.host(), cx) {
            overlay.dismiss_palette(workspace, input);
            self.switch_host(workspace, input, id, w, cx);
        } else {
            overlay.start_connection(workspace, ConnectHost::Saved(host), cx);
        }
    }
}

pub(crate) fn disconnect(app: &mut Desktop, key: &HostKey, w: &Window, cx: &mut Context<Desktop>) {
    if app
        .overlay
        .palette
        .as_ref()
        .and_then(|palette| palette.managed_host(key))
        .is_none()
        || !app.machines.multiple_hosts(cx)
    {
        return;
    }
    let Some(id) = app
        .machines
        .remote_view(key.id(), app.workspace.host(), cx)
        .map(RemoteView::id)
    else {
        return;
    };
    if id == HostViewId::current(cx) {
        app.overlay
            .dismiss_palette(&mut app.workspace, &mut app.input);
        app.machines
            .disconnect_host(&mut app.workspace, &mut app.input, w, cx);
    } else if let Some(view) = app.machines.host_view(id, cx) {
        view.update(cx, |app, cx| {
            app.machines
                .disconnect_host(&mut app.workspace, &mut app.input, w, cx);
        });
    }
    cx.notify();
}

pub(crate) fn confirm_forget(app: &mut Desktop, key: &HostKey, cx: &mut Context<Desktop>) {
    if let Some(host) = app
        .overlay
        .palette
        .as_ref()
        .and_then(|palette| palette.managed_host(key))
    {
        let page = Page::Answer(Confirmation::Forget(host.key.clone(), host.label.clone()));
        app.overlay
            .open_palette(&mut app.workspace, &mut app.input, Palette::new(page));
        cx.notify();
    }
}

impl Palette {
    pub(crate) fn openable_host(&self, key: &HostKey, access: &Access) -> Option<&SavedHost> {
        if self.busy()
            || !matches!(
                self.page,
                Page::Hosts(HostAction::Open, _) | Page::Commands(_)
            )
        {
            return None;
        }

        self.saved_hosts()
            .iter()
            .find(|host| host.key == *key && access.saved(host))
    }

    pub(crate) fn forget_action(&self, key: &HostKey) -> Option<HostAction> {
        match self.page {
            Page::Answer(Confirmation::Forget(ref selected, _)) if selected == key => {
                Some(HostAction::Open)
            }
            Page::Hosts(HostAction::Forget, ref hosts)
                if hosts.iter().any(|host| host.key == *key) =>
            {
                Some(HostAction::Forget)
            }
            _ => None,
        }
    }

    fn managed_host(&self, key: &HostKey) -> Option<&SavedHost> {
        let Page::Hosts(HostAction::Open, hosts) = &self.page else {
            return None;
        };
        hosts.iter().find(|host| !self.busy() && host.key == *key)
    }

    fn saved_hosts(&self) -> &[SavedHost] {
        match &self.page {
            Page::Commands(search) => &search.hosts,
            Page::Hosts(_, hosts) => hosts,
            _ => &[],
        }
    }

    fn update_saved_hosts(&mut self, result: kade_client::Result<Vec<SavedHost>>) {
        let hosts = match &mut self.page {
            Page::Commands(search) => {
                search.hosts = result.unwrap_or_default();
                return;
            }
            Page::Hosts(_, hosts) => hosts,
            _ => return,
        };

        match result {
            Ok(entries) => *hosts = entries,
            Err(error) if self.notice.is_none() => {
                self.notice = Some(if hosts.is_empty() {
                    error.to_string()
                } else {
                    "Home unavailable. Showing saved hosts.".into()
                });
            }
            Err(_) => {}
        }
    }

    pub(crate) fn saved_host_items(&self, query: &str) -> PaletteItems<'_> {
        let forget = matches!(self.page, Page::Hosts(HostAction::Forget, _));
        self.saved_hosts()
            .iter()
            .filter(|host| {
                let label = host.label.to_lowercase();
                query
                    .split_whitespace()
                    .all(|word| label.contains(word) || host.key.id().as_str().starts_with(word))
            })
            .map(|host| {
                let (action, detail) = if forget {
                    (
                        Command::RemoveSavedHost(host.key.clone()),
                        forget_scope(&host.key),
                    )
                } else {
                    (Command::OpenSavedHost(host.key.clone()), "Open machine")
                };
                (action, host.label.as_str(), detail)
            })
            .collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::preferences::test_host;
    use kade_config::commands::Builtin;

    #[test]
    fn lean_saved_host_refreshes() {
        let hosts = |ids: &str| {
            ids.bytes()
                .map(|id| test_host(id - b'a', "Same name"))
                .collect::<Vec<_>>()
        };

        for line in include_str!("../../tests/fixtures/saved-hosts.tsv").lines() {
            let [notice, reply, shown, row, status]: [&str; 5] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();

            for mode in [
                Page::Hosts(HostAction::Open, hosts("ab")),
                Page::Hosts(HostAction::Forget, hosts("ab")),
            ] {
                let mut palette = Palette::new(mode);
                let chosen = palette.saved_host_items("")[1].0.clone();
                palette.select(1, Some(chosen));
                palette.notice = (!notice.is_empty()).then(|| notice.into());

                palette.update_saved_hosts(if reply == "!" {
                    Err(kade_client::Error::Denied)
                } else {
                    Ok(hosts(reply))
                });

                assert!(palette.saved_hosts() == hosts(shown), "{line}");
                assert_eq!(palette.notice.as_deref().unwrap_or("-"), status, "{line}");

                let rows = palette.saved_host_items("");
                assert_eq!(
                    palette.selected_row(&rows),
                    (row != "-").then(|| row.parse().unwrap()),
                    "{line}"
                );
            }
        }
    }

    #[test]
    fn forget_confirmation_defaults_to_cancel_and_keeps_the_selected_key() {
        let key = test_host(0, "Build").key;
        let palette = Palette::new(Page::Answer(Confirmation::Forget(
            key.clone(),
            "Build".into(),
        )));
        assert!(!palette.has_query());
        assert!(matches!(
            palette.forget_action(&key),
            Some(HostAction::Open)
        ));
        assert!(palette.forget_action(&test_host(1, "Build").key).is_none());

        let Page::Answer(items) = &palette.page else {
            panic!("expected confirmation")
        };
        assert!(
            matches!(items.items().as_slice(),[(Command::Action(Builtin::RemoteHosts),"Cancel",""),(Command::RemoveSavedHost(id),"Forget on this device","")] if *id==key)
        );
    }

    #[test]
    fn saved_host_search_combines_label_words_and_id_prefix() {
        let host = test_host(0, "Build machine");
        let key = host.key.clone();
        let palette = Palette::new(Page::Hosts(HostAction::Open, vec![host]));

        for query in [
            "machine build",
            &format!("{} machine", &key.id().as_str()[..3]),
        ] {
            assert!(matches!(
                palette.saved_host_items(query).as_slice(),
                [(Command::OpenSavedHost(id), "Build machine", "Open machine")] if *id == key
            ));
        }

        assert!(palette.saved_host_items("123 machine").is_empty());
    }
}
