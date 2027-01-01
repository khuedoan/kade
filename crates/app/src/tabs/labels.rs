use crate::components::feedback::Feedback;
use crate::settings::Settings;
use crate::workspace::{TabEdit, TabView, WorkspaceView};
use kade_client::host::TerminalPresentation;
use kade_protocol::api::window::WindowView;
use kade_protocol::terminal::Activity;
use kade_protocol::{SessionId, WindowId};

pub(super) struct TabPresentation<'a> {
    pub(super) name: &'a str,
    pub(super) label: &'a str,
    pub(super) program: Option<&'a str>,
    pub(super) directory: Option<&'a str>,
}

impl<'a> TabPresentation<'a> {
    fn new(
        mode: kade_config::TabTitle,
        name: &'a str,
        automatic: bool,
        pane: Option<&'a str>,
        display: TerminalPresentation<'a>,
    ) -> Self {
        use kade_config::TabTitle;
        let TerminalPresentation {
            title,
            program,
            directory,
            ..
        } = display;
        let label = match mode {
            _ if !automatic => None,
            TabTitle::Name => None,
            TabTitle::Pane => title.or(pane),
            TabTitle::Program => program,
            TabTitle::Automatic => display.automatic_title(),
        }
        .unwrap_or(name);
        Self {
            name,
            label,
            program,
            directory,
        }
    }
}

/// Keep the dot and its text tied to the same pane, even in a split tab.
#[derive(Clone, Copy, Default)]
pub(crate) struct TabActivity<'report> {
    pub(crate) state: Activity,
    pub(crate) detail: &'report str,
}

impl WorkspaceView {
    pub(crate) fn rename_tab(
        &mut self,
        feedback: &mut Feedback,
        target: WindowId,
        name: Option<String>,
    ) {
        if let Some(tab) = self.catalog().live_window(target) {
            self.edit_tab(
                feedback,
                TabEdit::Rename {
                    session: tab.session,
                    tab: tab.id,
                    name,
                },
            );
        }
    }

    pub(super) fn tab_presentation<'a>(
        &'a self,
        settings: &Settings,
        tab: &'a TabView,
    ) -> TabPresentation<'a> {
        let focused = tab.layout.focused();
        let pane = focused.and_then(|id| self.panes().get(&id));
        let mut display = pane
            .and_then(|p| Some(self.host_activity().presentation(&p.resource, p.process?)))
            .unwrap_or_default();
        if let Some(pane) = pane {
            display.title = self.pane_automatic_label(pane).or(display.title);
            display.directory = self.pane_directory(pane);
        } else if let Some(file) = focused.and_then(|id| self.file_block(id)) {
            display.title = Some(file.label());
            display.directory = file.folder();
        }
        let confirmed = self
            .hosted_entry(tab)
            .map_or(tab.name.as_str(), |entry| entry.layout.name.as_str());
        let (name, automatic) = self.tab_title(tab.id, confirmed, tab.automatic_name);
        TabPresentation::new(
            settings.config.workspace.tab_title,
            name,
            automatic,
            pane.map(|p| p.title.as_str()),
            display,
        )
    }

    pub(crate) fn tab_label<'a>(&'a self, settings: &Settings, tab: &'a TabView) -> &'a str {
        self.tab_presentation(settings, tab).label
    }

    pub(crate) fn tab_activity(&self, settings: &Settings, tab: &TabView) -> TabActivity<'_> {
        if self.marks(tab.id).muted {
            return TabActivity::default();
        }

        tab.layout
            .pane_ids()
            .into_iter()
            .filter_map(|id| self.panes().get(&id))
            .filter_map(|pane| {
                Some(TabActivity {
                    state: pane.reported_activity?,
                    detail: pane.activity_detail.as_str(),
                })
            })
            .chain(
                self.hosted_entry(tab)
                    .map(|entry| self.hosted_tab_activity(settings, entry)),
            )
            .filter(|report| {
                settings
                    .config
                    .workspace
                    .activity_indicator_visible(report.state)
            })
            .max_by_key(|report| report.state)
            .unwrap_or_default()
    }

    pub(super) fn hosted_presentation<'a>(
        &'a self,
        settings: &Settings,
        entry: &'a WindowView,
        index: Option<usize>,
    ) -> TabPresentation<'a> {
        if let Some(index) = index {
            return self.tab_presentation(settings, &self.tabs()[index]);
        }
        let pane = self
            .catalog()
            .workspace()
            .and_then(|host| host.focused(entry));
        let display = pane.as_ref().map_or_default(|pane| {
            let mut display = self.host_activity().presentation(pane.name, pane.process);
            display.title = pane.label.or(display.title);
            display
        });
        let (name, automatic) =
            self.tab_title(entry.id, &entry.layout.name, entry.layout.automatic_name);
        TabPresentation::new(
            settings.config.workspace.tab_title,
            name,
            automatic,
            pane.map(|p| p.title),
            display,
        )
    }

    pub(crate) fn hosted_tab_label<'a>(
        &'a self,
        settings: &Settings,
        entry: &'a WindowView,
    ) -> &'a str {
        self.hosted_presentation(settings, entry, self.tabs().position(entry.id))
            .label
    }

    pub(crate) fn hosted_tab_activity(
        &self,
        settings: &Settings,
        entry: &WindowView,
    ) -> TabActivity<'_> {
        if self.marks(entry.id).muted {
            return TabActivity::default();
        }

        entry
            .layout
            .blocks
            .iter()
            .filter_map(|&block| {
                let resource = self.catalog().live_block(block)?;
                self.host_activity()
                    .presentation(resource.name, resource.process)
                    .activity
            })
            .filter(|(state, _)| settings.config.workspace.activity_indicator_visible(*state))
            .max_by_key(|(state, _)| *state)
            .map_or_default(|(state, detail)| TabActivity { state, detail })
    }

    pub(crate) fn session_unread(&self, session: SessionId) -> bool {
        let unread = |id| {
            let marks = self.marks(id);
            marks.unread && !marks.muted
        };
        self.catalog()
            .entries()
            .any(|tab| tab.session == Some(session) && unread(tab.id))
            || self.tabs().iter().any(|tab| {
                tab.session == Some(session) && self.catalog().opening(tab.id) && unread(tab.id)
            })
    }

    pub(crate) fn session_activity(
        &self,
        settings: &Settings,
        session: SessionId,
    ) -> Option<TabActivity<'_>> {
        self.catalog().live_sessions()?;
        let open = self
            .tabs()
            .iter()
            .filter(|tab| self.tab_session(tab) == Some(session))
            .map(|tab| self.tab_activity(settings, tab));

        let unopened = self
            .catalog()
            .entries()
            .filter(|tab| tab.session == Some(session) && self.tabs().position(tab.id).is_none())
            .map(|tab| self.hosted_tab_activity(settings, tab));

        open.chain(unopened).max_by_key(|report| report.state)
    }

    pub(crate) fn other_tab_attention(&self, settings: &Settings) -> Option<Activity> {
        let current = self.tabs().current();
        self.tabs()
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != self.tabs().active())
            .map(|(_, tab)| self.tab_activity(settings, tab))
            .chain(
                self.catalog()
                    .entries()
                    .filter(|entry| entry.id != current.id)
                    .map(|entry| self.hosted_tab_activity(settings, entry)),
            )
            .map(|report| report.state)
            .max()
            .filter(|activity| *activity >= Activity::Error)
    }
}

#[cfg(test)]
mod tests {
    use super::{TabPresentation, TerminalPresentation};
    use kade_config::TabTitle;

    #[test]
    fn title_modes_share_one_focused_process_and_preserve_explicit_names() {
        let display = TerminalPresentation {
            title: Some("Cargo.toml"),
            program: Some("nvim"),
            directory: Some("/projects/kade"),
            ..TerminalPresentation::default()
        };
        let tab = |mode, automatic| {
            TabPresentation::new(mode, "Editor", automatic, Some("shell"), display)
        };
        assert_eq!(tab(TabTitle::Automatic, true).label, "Cargo.toml");
        assert_eq!(tab(TabTitle::Pane, true).label, "Cargo.toml");
        assert_eq!(tab(TabTitle::Program, true).label, "nvim");
        assert_eq!(tab(TabTitle::Name, true).label, "Editor");
        for mode in [TabTitle::Automatic, TabTitle::Pane, TabTitle::Program] {
            let manual = tab(mode, false);
            assert_eq!(manual.label, "Editor");
            assert_eq!(manual.program, Some("nvim"));
            assert_eq!(manual.directory, Some("/projects/kade"));
        }
    }
}
