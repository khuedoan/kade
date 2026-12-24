pub(crate) mod commands;
mod input;
mod render;

use crate::actions;
use crate::actions::{
    Command, CommandSearch, DirectoryAction, FindStatus, NameEntry, Page, Palette, PaletteItems,
    PaneTarget, WindowPane,
};
use crate::blocks::Block;
use crate::hosts::saved::{self, SavedPage};
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::{TabView, WorkspaceView};
use gpui::{App, Context, Window};
use kade_client::PaneId;
use kade_client::session::structure::Rejection;
use kade_client::workspace::SessionSave;
use kade_config::commands::{Builtin, Origin};
use kade_protocol::SessionId;
use kade_protocol::api::window::SplitDirection;
use kade_protocol::names::{valid_pane_label, valid_tab_name};

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum LabelMatch {
    Exact,
    Prefix,
    WordStarts,
    Contains,
    OtherField,
}

fn label_match(label: &str, query: &str) -> LabelMatch {
    let label = label.to_lowercase();
    if label == query {
        LabelMatch::Exact
    } else if label.starts_with(query) {
        LabelMatch::Prefix
    } else if query.split_whitespace().all(|term| {
        label
            .split(|ch: char| !ch.is_alphanumeric())
            .any(|word| word.starts_with(term))
    }) {
        LabelMatch::WordStarts
    } else if query.split_whitespace().all(|term| label.contains(term)) {
        LabelMatch::Contains
    } else {
        LabelMatch::OtherField
    }
}

const fn command_order(command: &Command) -> u8 {
    match command {
        Command::Action(Builtin::NewTab) => 0,
        Command::Action(Builtin::GoToDirectory) | Command::BrowseDirectory(_, _) => 1,
        Command::Action(Builtin::Split(SplitDirection::Right)) => 2,
        Command::Action(Builtin::Split(SplitDirection::Down)) => 3,
        Command::Action(Builtin::NewFloatingTerminal) => 4,
        Command::Action(Builtin::FindTerminalText) => 5,
        Command::Action(Builtin::ToggleSidebar) => 6,
        Command::Action(Builtin::TabOverview) => 7,
        Command::Action(Builtin::Activity) => 8,
        Command::Action(Builtin::ConnectToHost) => 9,
        _ => 10,
    }
}

fn rank_matches<'a>(mut items: PaletteItems<'a>, query: &str) -> PaletteItems<'a> {
    if query.is_empty() {
        items.sort_by_key(|(command, ..)| command_order(command));
    } else {
        items.sort_by_cached_key(|(command, label, _)| {
            (label_match(label, query), command_order(command))
        });
    }
    items
}

impl Desktop {
    pub(crate) fn open_pane_picker(&mut self, cx: &Context<Self>) {
        let palette = Palette {
            page: Page::Panes {
                other: self.other_host_panes(cx),
            },
            target: self
                .workspace
                .focused_display_pane()
                .map(|id| Command::FocusPane(PaneTarget::Attached(id))),
            ..Default::default()
        };
        self.overlay
            .open_palette(&mut self.workspace, &mut self.input, palette);
    }

    pub(crate) fn toggle_palette(&mut self, cx: &mut Context<Self>) {
        self.input.shortcuts.clear();

        if self
            .overlay
            .palette
            .as_ref()
            .is_some_and(|palette| palette.anchor().is_none())
        {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
        } else {
            let search = CommandSearch {
                tab_hosts: self.other_tab_hosts(cx),
                panes: self.other_host_panes(cx),
                sessions: self.session_search(cx),
                ..Default::default()
            };
            saved::show(self, SavedPage::Commands(search), cx);
        }

        cx.notify();
    }

    fn other_host_panes(&self, cx: &Context<Self>) -> Vec<WindowPane> {
        let mut panes = Vec::new();

        for (host, app) in self.other_hosts(cx) {
            let label = app.workspace.host_display_name();

            for tab in app.workspace.tabs().iter() {
                for (index, id) in app
                    .workspace
                    .file_panes()
                    .expand(&tab.layout)
                    .pane_ids()
                    .into_iter()
                    .enumerate()
                {
                    panes.push(WindowPane {
                        target: PaneTarget::View { host, pane: id },
                        label: app.workspace.block_label(id).to_owned(),
                        detail: format!("{label} · {} · Pane {}", tab.name, index + 1),
                    });
                }
            }

            panes.extend(app.workspace.unattached_panes().map(|pane| {
                let display = app
                    .workspace
                    .host_activity()
                    .presentation(pane.name, pane.process);
                WindowPane {
                    target: PaneTarget::Activity {
                        host,
                        address: pane.process,
                    },
                    label: pane.display_label(display).to_owned(),
                    detail: format!("{label} · {}", pane.title),
                }
            }));
        }

        panes
    }

    pub(crate) fn palette_items<'a>(
        &'a self,
        palette: &'a Palette,
        w: &Window,
        cx: &'a App,
    ) -> PaletteItems<'a> {
        if palette.busy() {
            return Vec::new();
        }

        let name = palette.query.as_str().trim();
        let query = name.to_lowercase();
        let mode = &palette.page;

        match mode {
            Page::GettingStarted(guide) => guide.items(
                &query,
                |action| self.command_item(action, w),
                |command| self.can_run(command, w),
            ),
            Page::Commands(search) => self.command_results(palette, search, &query, w, cx),
            Page::PaneActions(Some(_)) => self.pane_menu(w),
            Page::PaneActions(None) => actions::matching_builtins(&query)
                .filter(|action| action.allows(Origin::PaneMenu))
                .filter_map(|action| self.command_item(action, w))
                .collect(),
            Page::ActionPrompt(_) => palette.prompt_items(&self.settings.config, &query),

            Page::Entry(entry) => self.workspace.name_items(*entry, name),
            Page::Sessions(_) | Page::ManageSessions(_) | Page::TabSession(_) => {
                rank_matches(self.workspace.session_items(&query, mode), &query)
            }

            Page::Directory {
                action: DirectoryAction::Insert(pane),
                ..
            }
            | Page::RecentHostPaths(pane)
            | Page::Services { pane, .. }
                if self.workspace.focused_pane() != Some(*pane) =>
            {
                Vec::new()
            }
            Page::Worktrees(paths) => actions::CommandPaletteSelector {
                values: paths,
                name: String::as_str,
                subtitle: |_| "Git worktree",
            }
            .items(&query, |path| Command::NewInDirectory(path.clone())),
            Page::Directory { .. } => palette.directory_items(),
            Page::RecentHostPaths(pane) => actions::CommandPaletteSelector {
                values: &self.previews.recent_paths,
                name: String::as_str,
                subtitle: |_| "Insert",
            }
            .items(&query, |path| Command::PastePath(*pane, path.clone())),

            Page::Services { pane, entries } => actions::CommandPaletteSelector {
                values: entries,
                name: |service| &service.label,
                subtitle: |service| &service.owner,
            }
            .items(&query, |service| Command::OpenPort(*pane, service.port)),

            Page::TabActions { target, .. } => target.actions(self, cx),
            Page::SidebarOptions { entries, .. } => actions::SidebarEntry::items(entries),
            Page::SidebarActions { menu, .. } => menu.items(self, w, cx),
            Page::Tabs { other, session } => self.tab_items(&query, other, *session, cx),
            Page::MovePane(source)
                if self.workspace.active_tab_in_scope()
                    && self.workspace.layout().focused() == Some(*source) =>
            {
                self.workspace
                    .local_tab_items(&self.settings, &query, None, Some(*source))
            }

            Page::Answer(answer) => answer.items(),
            Page::Devices(_) | Page::Share { .. } => mode.device_items(&query),
            Page::Connect(_) if self.machines.can_submit_host_address(palette) => {
                vec![(Command::SubmitHostAddress, "Connect", "Enter")]
            }
            Page::Connect(_) | Page::MovePane(_) | Page::FindText { .. } | Page::SidebarFilter => {
                Vec::new()
            }
            Page::Hosts(..) => palette.saved_host_items(&query),
            Page::PortForwards(target) => self.workspace.forward_items(target.as_ref(), name, cx),
            Page::SessionForwards(id) => self.workspace.list_forwards(Some(*id), &query, cx),

            Page::FileLinks(files) => files.items(&query),
            Page::FilePath(_) => self.workspace.file_path_items(palette),

            Page::Activity => self.activity.items(&query),
            Page::Panes { other, .. } => self.workspace.pane_items(&query, other),
        }
    }

    fn command_results<'a>(
        &'a self,
        palette: &'a Palette,
        search: &'a CommandSearch,
        query: &str,
        w: &Window,
        cx: &'a App,
    ) -> PaletteItems<'a> {
        let builtin =
            actions::matching_builtins(query).filter_map(|action| self.command_item(action, w));
        let custom = self
            .settings
            .config
            .desktop_commands()
            .filter(|name| actions::matches_query(query, [name]))
            .filter_map(|name| {
                let command = Command::CustomAction(name.to_owned());
                self.can_run(&command, w)
                    .then(|| (command, name, self.input.shortcuts.hint(name)))
            });
        let mut items: PaletteItems<'_> = builtin.chain(custom).collect();

        if !query.is_empty() {
            items.extend(self.tab_items(query, &search.tab_hosts, None, cx));
            items.extend(self.workspace.pane_items(query, &search.panes));
            items.extend(self.workspace.session_items(query, &palette.page));
            items.extend(
                palette
                    .saved_host_items(query)
                    .into_iter()
                    .filter(|(command, ..)| {
                        matches!(command, Command::OpenSavedHost(key)
                        if palette.openable_host(key, &self.machines.access).is_some())
                    }),
            );
        }

        for (action, label, hint) in [
            (Command::CopyHostKey, "Copy host public key", "Iroh"),
            (Command::PairDevice, "Share this machine", ""),
            (Command::Devices, "Paired devices", ""),
        ] {
            if self.can_run(&action, w) && actions::matches_query(query, [label]) {
                items.push((action, label, hint));
            }
        }
        rank_matches(items, query)
    }

    fn command_item(&self, action: Builtin, w: &Window) -> Option<(Command, &'static str, &str)> {
        let command = Command::from(action);
        self.can_run(&command, w).then(|| {
            (
                command,
                action.label(),
                self.input.shortcuts.hint(action.invocation()),
            )
        })
    }

    fn pane_menu(&self, w: &Window) -> PaletteItems<'_> {
        let layout = self.workspace.layout();
        let zoom = if layout.zoomed() {
            "Restore splits"
        } else {
            "Zoom"
        };
        let layer = if layout.focused_is_floating() {
            "Dock"
        } else {
            "Float"
        };

        let mut items: PaletteItems<'_> = [
            (Builtin::Split(SplitDirection::Right), "Split right"),
            (Builtin::Split(SplitDirection::Down), "Split down"),
            (Builtin::ZoomOrRestorePane, zoom),
            (Builtin::FloatOrDockPane, layer),
            (Builtin::MinimizeFloat, "Minimize"),
            (Builtin::MovePaneToTab, "Move to tab…"),
            (Builtin::RenamePane, "Rename…"),
        ]
        .into_iter()
        .filter_map(|(action, label)| {
            let (command, _, hint) = self.command_item(action, w)?;
            Some((command, label, hint))
        })
        .collect();

        items.push((Command::ShowPaneActions, "More actions…", ""));
        items.extend(self.command_item(Builtin::ClosePane, w));

        items
    }
}

impl Overlay {
    pub(crate) fn open_find(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        pane: PaneId,
    ) {
        self.open_palette(
            workspace,
            input,
            Palette::new(Page::FindText {
                pane,
                status: FindStatus::Idle,
            }),
        );
    }

    pub(crate) fn find_palette(&self) -> Option<&Palette> {
        self.palette
            .as_ref()
            .filter(|palette| matches!(palette.page, Page::FindText { .. }))
    }

    pub(crate) fn sidebar_filter_palette(&self) -> Option<&Palette> {
        self.palette
            .as_ref()
            .filter(|palette| matches!(palette.page, Page::SidebarFilter))
    }

    pub(crate) fn finish_sidebar_filter(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        cx: &mut Context<Desktop>,
    ) {
        if self.sidebar_filter_palette().is_some() {
            self.dismiss_palette(workspace, input);
            cx.notify();
        }
    }

    pub(crate) fn open_palette(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
        next: Palette,
    ) {
        input.cancel_startup_input();
        workspace.cancel_session_save();
        input.keyboard.closing = None;
        self.dismiss_palette(workspace, input);
        self.palette = Some(next);
    }

    pub(crate) const fn accept_palette(&mut self) -> Option<Palette> {
        self.palette.take()
    }

    pub(crate) fn dismiss_palette(
        &mut self,
        workspace: &mut WorkspaceView,
        input: &mut InputState,
    ) {
        if let Some(Palette {
            page: Page::FindText { pane, .. },
            ..
        }) = self.accept_palette()
        {
            input.cancel_copy_find();
            if let Some(owner) = workspace.screen_mut(pane) {
                owner.finish_find();
            }
        }
    }
}

impl WorkspaceView {
    fn checked_session_save(
        &self,
        id: Option<SessionId>,
        name: &str,
    ) -> Result<SessionSave, Rejection> {
        let save = id.map_or_else(
            || SessionSave::Create((!name.is_empty()).then(|| name.to_owned())),
            |id| SessionSave::Rename(id, name.to_owned()),
        );
        self.catalog().check_session_save(self.host(), &save)?;
        Ok(save)
    }

    fn name_items(&self, entry: NameEntry, name: &str) -> PaletteItems<'static> {
        let name = (!name.is_empty()).then_some(name);
        let (command, label) = match entry {
            NameEntry::Session(id) => {
                let Ok(save) = self.checked_session_save(id, name.unwrap_or_default()) else {
                    return Vec::new();
                };
                (Command::SaveSession(save), "Save session")
            }
            NameEntry::Pane(id) if self.panes().contains_key(&id) && valid_pane_label(name) => {
                let label = if name.is_some() {
                    "Save pane label"
                } else {
                    "Restore Default Title"
                };
                (Command::SetPaneLabel(id, name.map(str::to_owned)), label)
            }
            NameEntry::Tab(target)
                if self.catalog().live_window(target).is_some()
                    && name.is_none_or(valid_tab_name) =>
            {
                let label = if name.is_some() {
                    "Save tab name"
                } else {
                    "Restore Default Title"
                };
                (Command::SetTabName(target, name.map(str::to_owned)), label)
            }
            _ => return Vec::new(),
        };
        vec![(command, label, "↩")]
    }

    fn pane_items<'a>(&'a self, query: &str, other: &'a [WindowPane]) -> PaletteItems<'a> {
        let active = self.tabs().active();
        let panes = |(index, tab): (usize, &'a TabView)| {
            self.file_panes()
                .expand(&tab.layout)
                .ordered_panes()
                .into_iter()
                .filter_map(move |id| {
                    let block = self.block(id);
                    let label = self.block_label(id);
                    let detail = match block {
                        Block::File(file) => actions::matches_query(
                            query,
                            [file.selected().path().as_ref(), &tab.name],
                        )
                        .then(|| file.folder().unwrap_or(&tab.name)),
                        Block::Terminal(pane, _) => {
                            let status = pane.message().unwrap_or(&pane.activity_detail);
                            let directory = self.pane_directory(pane).unwrap_or_default();
                            actions::matches_query(
                                query,
                                [label, &pane.title, &tab.name, directory, status],
                            )
                            .then_some(
                                if status.is_empty() && !directory.is_empty() {
                                    directory
                                } else if index == active {
                                    status
                                } else {
                                    tab.name.as_str()
                                },
                            )
                        }
                    }?;
                    Some((Command::FocusPane(PaneTarget::Attached(id)), label, detail))
                })
        };

        panes((active, &self.tabs()[active]))
            .chain(
                self.tabs()
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| *index != active && !query.is_empty())
                    .flat_map(panes),
            )
            .chain(
                self.unattached_panes()
                    .map(|pane| {
                        let display = self.host_activity().presentation(pane.name, pane.process);
                        (pane.display_label(display), pane)
                    })
                    .filter(|(label, pane)| actions::matches_query(query, [*label, pane.name]))
                    .map(|(label, pane)| {
                        (
                            Command::FocusPane(PaneTarget::Host(pane.process)),
                            label,
                            "On this host",
                        )
                    }),
            )
            .chain(
                other
                    .iter()
                    .filter(|pane| {
                        !query.is_empty()
                            && actions::matches_query(query, [&pane.label, &pane.detail])
                    })
                    .map(|pane| {
                        (
                            Command::FocusPane(pane.target.clone()),
                            pane.label.as_str(),
                            pane.detail.as_str(),
                        )
                    }),
            )
            .collect()
    }
}
