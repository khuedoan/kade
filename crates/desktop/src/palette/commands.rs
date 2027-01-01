mod results;

use self::results::{Entry, Results};
use super::render::{PickerRows, RowKind};
use crate::actions::{
    Command, ForwardAction, HostAction, NameEntry, Page, Palette, PaletteItems, PaneTarget,
    SessionAction, TabAction,
};
use crate::blocks::preview::{FileAction, FileDrag};
use crate::components::buttons;
use crate::components::chrome::{ActivityIndicator, metrics};
use crate::tabs::drag::{TabDrag, TabTarget};
use crate::theme::Ui;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::prelude::*;
use gpui::{
    App, Div, ElementId, FontWeight, OperatingSystem, SharedString, Stateful, UniformList,
    WeakEntity, Window, div, px, rgb,
};
use kade_config::commands::Builtin;
use kade_preview::navigation::Step;
use kade_protocol::WindowId;
use kade_protocol::api::window::SplitDirection;
use std::borrow::Cow;
use std::ops::Range;

fn command_icon(command: &Command) -> &'static str {
    match command {
        Command::OtherHostSession { target, action, .. } => command_icon(&action.command(*target)),
        Command::Action(Builtin::NewTab | Builtin::NewSession) | Command::NewSessionTab(_) => {
            "plus"
        }
        Command::ShowAllTabs
        | Command::BrowseSession(_)
        | Command::Action(Builtin::SwitchSession) => "layers",
        Command::Action(
            Builtin::GoToDirectory | Builtin::InsertFolder | Builtin::RecentHostPaths,
        )
        | Command::BrowseDirectory(..) => "folder",

        Command::Action(Builtin::Split(SplitDirection::Right | SplitDirection::Left)) => {
            "columns-2"
        }
        Command::Action(Builtin::Split(
            SplitDirection::Up | SplitDirection::Down | SplitDirection::BestFit,
        )) => "rows-2",
        Command::Action(Builtin::NewFloatingTerminal | Builtin::FloatOrDockPane) => {
            "picture-in-picture-2"
        }

        Command::Action(
            Builtin::FindTerminalText
            | Builtin::FindPane
            | Builtin::FilterSidebar
            | Builtin::SwitchTab,
        ) => "search",
        Command::Action(Builtin::ToggleSidebar) => "panel-left",
        Command::Action(Builtin::TabOverview)
        | Command::OpenTab(_)
        | Command::OpenHostTab { .. } => "layout-grid",
        Command::Action(Builtin::NewTerminal | Builtin::QuickTerminal) | Command::FocusPane(_) => {
            "terminal"
        }
        Command::Action(
            Builtin::Activity
            | Builtin::ActivitySession
            | Builtin::ActivityPriority
            | Builtin::ToggleActivitySidebar,
        ) => "bell",
        Command::Action(Builtin::QuickPreview | Builtin::PreviewVisibleFile) => "eye",
        Command::Action(Builtin::ConnectToHost | Builtin::RemoteHosts)
        | Command::OpenSavedHost(_) => "globe",

        Command::PairDevice => "link",
        Command::Devices => "laptop",
        Command::Action(Builtin::ClosePane | Builtin::CloseTab)
        | Command::CloseListedTab(_)
        | Command::OtherHostTab {
            action: TabAction::Close,
            ..
        } => "x",
        Command::FilePaneAction(_, _, FileAction::Save) => "download",
        Command::FilePaneAction(_, _, FileAction::Open) => "external-link",
        Command::FilePaneAction(_, _, FileAction::File(Step::Previous)) => "chevron-left",
        Command::FilePaneAction(_, _, FileAction::File(Step::Next)) => "chevron-right",
        Command::ShowPaneActions => "ellipsis",
        Command::Action(Builtin::RenamePane | Builtin::RenameTab)
        | Command::OpenTabRename(_)
        | Command::OtherHostTab {
            action: TabAction::Rename,
            ..
        }
        | Command::EditSession(_) => "tag",
        Command::Action(Builtin::MoveSessionEarlier) | Command::OrderSession(_, -1) => "chevron-up",
        Command::Action(Builtin::MoveSessionLater) | Command::OrderSession(_, _) => "chevron-down",
        Command::DeleteSession(_)
        | Command::Action(Builtin::MinimizeFloat | Builtin::MinimizeAllFloats) => "minus",
        Command::Action(Builtin::MovePaneToTab | Builtin::MovePaneToNewTab) => "arrow-right",
        Command::Action(Builtin::ToggleFocusMode | Builtin::ZoomOrRestorePane) => "maximize-2",
        _ => "command",
    }
}

impl Palette {
    pub(super) fn empty_message(&self) -> &str {
        if let Some(notice) = &self.notice {
            return notice;
        }

        match &self.page {
            Page::Panes { .. } => "No matching panes",
            Page::Sessions(_) if self.load.is_some() => "Searching saved hosts…",
            Page::Sessions(_)
            | Page::ManageSessions(SessionAction::Rename)
            | Page::TabSession(_) => "No matching sessions",
            Page::ManageSessions(SessionAction::Remove) => "No matching empty sessions",

            Page::Commands(_) => "No results",
            Page::ActionPrompt(_) => "No matching choices",
            Page::FileLinks(_) => "No matching files",
            Page::Activity if self.query.is_empty() => "No program activity",
            Page::Activity => "No matching activity",

            Page::Entry(NameEntry::Tab(_)) => "Enter a tab name",
            Page::Entry(NameEntry::Session(Some(_))) if self.query.is_empty() => {
                "Type a new session name"
            }
            Page::Entry(NameEntry::Session(_)) => "Enter a session name",
            Page::Entry(NameEntry::Pane(_)) => "Enter a valid pane title",
            Page::TabActions { .. } => "Tab closed",
            Page::SidebarActions { .. } => "No available actions",
            Page::PaneActions(_) => "No pane actions",

            Page::PortForwards(_) => "Enter a port or a host socket name",
            Page::Devices(ids) if ids.is_empty() => "No paired devices",
            Page::Devices(_) => "No matching devices",
            Page::Hosts(..) => "No saved machines",
            _ => "No matching tabs",
        }
    }
}

struct PickerTab<'a> {
    owner: &'a Desktop,
    target: TabTarget,
}

impl Command {
    const fn local_tab(&self) -> Option<&WindowId> {
        match self {
            Self::OpenTab(target) | Self::MovePane { target, .. } => Some(target),
            _ => None,
        }
    }

    const fn is_tab(&self) -> bool {
        self.local_tab().is_some() || matches!(self, Self::OpenHostTab { .. })
    }

    fn picker_tab<'a>(&self, app: &'a Desktop, cx: &'a Context<Desktop>) -> Option<PickerTab<'a>> {
        if let Self::OpenHostTab { host, target } = self {
            let host = app.machines.host_view(*host, cx)?;
            let owner = host.read(cx);
            owner.workspace.tab_selection(*target)?;
            return Some(PickerTab {
                owner,
                target: TabTarget {
                    host: host.downgrade(),
                    id: *target,
                },
            });
        }
        Some(PickerTab {
            owner: app,
            target: TabTarget {
                host: cx.weak_entity(),
                id: *self.local_tab()?,
            },
        })
    }

    const fn search_kind(&self) -> Option<&'static str> {
        match self {
            Self::FocusPane(_) => Some("Pane"),
            Self::OpenTab(_) | Self::OpenHostTab { .. } => Some("Tab"),
            Self::OpenSavedHost(_) => Some("Host"),
            _ => None,
        }
    }

    fn row_id(&self, index: usize) -> ElementId {
        if let Some(target) = self.local_tab() {
            return format!("tab/{target}").into();
        }

        match self {
            Self::OpenHostTab { host, target } => format!("tab/{host:?}/{target}").into(),
            Self::FocusPane(PaneTarget::Attached(id)) => ("picker-pane", id.get()).into(),
            Self::FocusPane(PaneTarget::Host(address)) => format!("pane/{address}").into(),
            Self::FocusPane(PaneTarget::View { host, pane }) => {
                format!("window/{host:?}/{pane}").into()
            }
            Self::FocusPane(PaneTarget::Activity { host, address }) => {
                format!("activity/{host:?}/{address}").into()
            }

            Self::ForwardPort(ForwardAction::Inspect(target)) => format!("forward/{target}").into(),
            Self::OpenPort(pane, port) => format!("service/{pane}/{port}").into(),

            Self::BrowseSession(id) => format!("session/{id}").into(),
            Self::BrowseHostSession { host, session } => {
                format!("session/{host:?}/{session}").into()
            }
            Self::BrowseRemoteSession { host, session } => {
                format!("remote-session/{}/{session}", host.key.id()).into()
            }
            Self::OpenSavedHost(key) | Self::RemoveSavedHost(key) => {
                format!("host/{}", key.id()).into()
            }
            _ => ("picker-command", index).into(),
        }
    }
}

#[derive(Clone)]
struct PickerTooltip {
    app: WeakEntity<Desktop>,
    target: Command,
}

impl PickerTooltip {
    fn attach(row: Stateful<Div>, command: &Command, cx: &Context<Desktop>) -> Stateful<Div> {
        if !matches!(
            command,
            Command::FocusPane(PaneTarget::Activity { .. })
                | Command::ForwardPort(ForwardAction::Inspect(_))
                | Command::OpenPort(..)
                | Command::OpenSavedHost(_)
                | Command::RemoveSavedHost(_)
                | Command::BrowseSession(_)
                | Command::BrowseHostSession { .. }
                | Command::BrowseRemoteSession { .. }
        ) {
            return row;
        }

        let tip = Self {
            app: cx.weak_entity(),
            target: command.clone(),
        };
        row.tooltip(move |_, cx| cx.new(|_| tip.clone()).into())
    }
}

impl Render for PickerTooltip {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(view) = self.app.upgrade() else {
            return div();
        };

        let app = view.read(cx);
        let ui = app.settings.ui();
        let field = |text: &str| buttons::tooltip_field(w, text.to_owned(), 4);

        if let Command::FocusPane(PaneTarget::Activity { host, address }) = &self.target {
            let Some(report) = app.activity.report(*host, *address) else {
                return div();
            };

            return buttons::tooltip_rows(ui)
                .child(field(report.title).font_weight(FontWeight::MEDIUM))
                .when(!report.location.is_empty(), |tip| {
                    tip.child(field(&report.location).text_color(rgb(ui.muted)))
                })
                .child(field(report.summary));
        }

        let Some((_, label, detail)) = app.overlay.palette.as_ref().and_then(|palette| {
            app.palette_items(palette, w, cx)
                .into_iter()
                .find(|(command, _, _)| *command == self.target)
        }) else {
            return div();
        };

        buttons::tooltip_rows(ui)
            .child(field(label).font_weight(FontWeight::MEDIUM))
            .when(!detail.is_empty(), |tip| tip.child(field(detail)))
            .when_some(
                app.session_indicator(&self.target, cx),
                |tip, (_, status)| tip.child(field(status).text_color(rgb(ui.muted))),
            )
    }
}

fn command_label(
    label: &SharedString,
    icon: Option<(&'static str, u32)>,
    grip: Option<u32>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .min_w_0()
        .when_some(icon, |row, (icon, color)| {
            row.child(buttons::icon(icon, 15., color))
        })
        .when_some(grip, |row, color| {
            row.child(buttons::icon("grip-vertical", 14., color).cursor_move())
        })
        .child(div().min_w_0().truncate().child(label.clone()))
}

fn session_detail(ui: Ui, detail: SharedString, current: bool) -> Div {
    let check = div()
        .flex_none()
        .size(px(metrics::ICON))
        .when(current, |slot| {
            slot.child(buttons::icon("check", metrics::ICON, ui.text))
        });

    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(2. * metrics::STEP))
        .when(!detail.is_empty(), |end| {
            end.child(buttons::picker_hint(ui, detail))
        })
        .child(check)
}

impl Desktop {
    fn session_indicator<'a>(
        &'a self,
        command: &Command,
        cx: &'a App,
    ) -> Option<(ActivityIndicator, &'a str)> {
        let (host, session) = match command {
            Command::BrowseSession(session) => (self, session),
            Command::BrowseHostSession { host, session } => {
                (self.machines.host_view(*host, cx)?.read(cx), session)
            }
            _ => return None,
        };

        let report = host.workspace.session_activity(&host.settings, *session)?;
        let dot = host
            .settings
            .tab_activity_indicator(self.settings.ui(), report.state)?;
        Some((dot, report.detail))
    }
}

impl WorkspaceView {
    fn matches_session_filter(&self, command: &Command) -> bool {
        let scope = self.preferences().session_scope.as_ref();
        match command {
            Command::BrowseSession(id) => scope == Some(id),
            Command::ShowAllTabs => scope.is_none(),
            _ => false,
        }
    }
}

impl Palette {
    pub(super) fn command_list(
        &self,
        items: PaletteItems<'_>,
        selected_index: Option<usize>,
        rows: PickerRows,
        cx: &Context<Desktop>,
    ) -> UniformList {
        let results = Results::new(self, items, selected_index);

        gpui::uniform_list(
            "commands-list",
            results.entries.len(),
            cx.processor(move |app, range: Range<usize>, _, cx| {
                range
                    .map(|index| results.row(index, rows, app, cx))
                    .collect()
            }),
        )
        .w_full()
        .track_scroll(&self.scroll)
    }
}

impl Entry {
    fn detail(&self, kind: Option<&str>, name: Option<&str>, os: OperatingSystem) -> SharedString {
        let mut detail = match self.command {
            Command::Action(_) | Command::CustomAction(_) => {
                buttons::shortcut_label(&self.hint, os)
            }
            _ => self.hint.clone(),
        };
        for prefix in [name, kind].into_iter().flatten() {
            detail = if detail.is_empty() {
                prefix.to_owned()
            } else {
                format!("{prefix} · {detail}")
            };
        }

        detail.into()
    }

    fn distinct_name<'a>(
        &'a self,
        app: &Desktop,
        fallback: Option<&'a str>,
    ) -> Option<Cow<'a, str>> {
        if !self.duplicate {
            return None;
        }

        match &self.command {
            Command::FocusPane(PaneTarget::Attached(id)) => {
                let tab = app.workspace.tabs().containing(*id)?;
                let panes = app.workspace.tabs()[tab].layout.pane_ids();
                let index = panes.iter().position(|pane| pane == id)?;
                Some(Cow::Owned(format!("Pane {}", index + 1)))
            }
            Command::FocusPane(PaneTarget::Host(address)) => app
                .workspace
                .catalog()
                .process_name(*address)
                .map(|name| Cow::Owned(name.to_owned())),
            Command::OpenSavedHost(key) | Command::RemoveSavedHost(key) => {
                Some(Cow::Owned(format!("{:.8}", key.id())))
            }
            _ => fallback
                .filter(|name| *name != self.label.as_ref())
                .map(Cow::Borrowed),
        }
    }
}

impl Results {
    fn row(
        &self,
        index: usize,
        rows: PickerRows,
        app: &Desktop,
        cx: &Context<Desktop>,
    ) -> Stateful<Div> {
        use crate::components::chrome::Pressable as _;

        let entry = &self.entries[index];
        let Entry { command, label, .. } = entry;
        let ui = app.settings.ui();
        let selected = self.selected == Some(index);
        let stacked = rows.kind == RowKind::Stacked;
        let show_icon = rows.kind == RowKind::Action;

        let tab = command.picker_tab(app, cx);
        let owner = tab.as_ref().map_or(app, |tab| tab.owner);
        let workspace = tab
            .as_ref()
            .and_then(|tab| owner.workspace.tabs().position(tab.target.id))
            .map(|i| &owner.workspace.tabs()[i]);
        let hosted = tab
            .as_ref()
            .and_then(|tab| owner.workspace.catalog().tab(tab.target.id));

        let stable_name = workspace
            .map(|tab| tab.name.as_str())
            .or_else(|| hosted.map(|tab| tab.layout.name.as_str()));
        let name = entry.distinct_name(app, stable_name);
        let kind = self.search_kind(command);
        let detail = entry.detail(kind, name.as_deref(), cx.platform_info().os);

        let drop_target = tab.filter(|_| self.accepts_drops()).map(|tab| tab.target);
        let file = FileDrag::picked(app, command, cx);
        let reorder = hosted.is_some() && self.reorderable();

        let tab_activity = workspace
            .map(|tab| owner.workspace.tab_activity(&owner.settings, tab))
            .or_else(|| {
                hosted.map(|tab| owner.workspace.hosted_tab_activity(&owner.settings, tab))
            });
        let (dot, description) = if !rows.anchored
            && let Some((dot, status)) = app.session_indicator(command, cx)
        {
            (Some(dot), format!("{detail} · {status}").into())
        } else {
            let dot = tab_activity
                .and_then(|report| app.settings.tab_activity_indicator(ui, report.state));
            (dot, detail.clone())
        };

        let action = command.clone();
        let color = if selected { ui.accent } else { ui.muted };
        let icon = show_icon.then(|| (command_icon(command), color));
        let row = buttons::picker_row(ui, command.row_id(index), label, rows.height(), selected);
        let row = PickerTooltip::attach(row, command, cx)
            .when(!description.is_empty(), |row| {
                row.aria_description(description)
            })
            .justify_between()
            .when(stacked, |row| {
                row.flex_col().items_start().justify_center().gap(px(3.))
            })
            .text_size(px(metrics::LABEL))
            .when(selected, |d| d.text_color(rgb(ui.title)))
            .when_some(drop_target, |row, target| {
                let row = row.debug_selector(move || format!("picker-tab-{index}"));
                let drag = if reorder {
                    TabDrag::Reorder
                } else {
                    TabDrag::Fixed
                };
                target.bind(row, None, label.clone(), drag, ui, cx)
            })
            .on_press_unless(
                reorder || file.is_some(),
                cx.listener(move |app, _, w, cx| {
                    if app.overlay.palette.as_ref().is_some_and(|p| !p.busy()) {
                        app.run(&action, w, cx);
                    }
                }),
            )
            .when_some(file, |row, file| file.attach(row, ui, cx))
            .child(
                command_label(label, icon, reorder.then_some(ui.muted))
                    .when(stacked, Styled::w_full)
                    .when_some(dot, |row, indicator| row.child(indicator.dot())),
            );

        if let Command::OpenSavedHost(key) = command
            && matches!(
                app.overlay.palette.as_ref().map(|p| &p.page),
                Some(Page::Hosts(HostAction::Open, _))
            )
        {
            return row.child(app.machine_controls(key, index, cx));
        }
        match rows.kind {
            RowKind::Session => {
                let current = app.workspace.matches_session_filter(command);
                row.aria_selected(current)
                    .child(session_detail(ui, detail, current))
            }
            _ if detail.is_empty() => row,
            RowKind::Stacked => row.child(buttons::picker_detail(ui, detail).w_full()),
            RowKind::Inline => row.child(buttons::picker_hint(ui, detail)),
            RowKind::Action => row.child(
                buttons::picker_hint(ui, detail)
                    .when(selected, |hint| hint.text_color(rgb(ui.title))),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Entry};
    use crate::hosts::preferences::test_host;
    use crate::session::{test_session, test_tab};
    use gpui::OperatingSystem::Linux;
    use std::sync::Arc;

    #[test]
    fn only_command_shortcuts_change_spelling() {
        let row = |command, hint: &str| Entry {
            command,
            label: "Build".into(),
            hint: hint.to_owned(),
            duplicate: false,
        };
        let binding = "ctrl+b > t";
        let action = row(Command::CustomAction("Build".into()), binding);
        assert_eq!(action.detail(None, None, Linux).as_ref(), "Ctrl+B → T");
        assert_eq!(action.hint, binding);

        for hint in [binding, "~/Projects/Build", "Current tab", "Alt X"] {
            let tab = row(Command::OpenTab(test_tab("build")), hint);
            assert_eq!(tab.detail(None, None, Linux).as_ref(), hint);
            assert_eq!(
                tab.detail(Some("Tab"), Some("Local"), Linux).as_ref(),
                format!("Tab · Local · {hint}")
            );
        }
    }

    #[test]
    fn remote_rows_are_stable_and_separate_even_when_names_and_sessions_match() {
        let command = |id| Command::BrowseRemoteSession {
            host: Arc::new(test_host(id, "Build host")),
            session: test_session("same-session-id"),
        };

        let a = command(0);
        let b = command(1);

        assert_ne!(a.row_id(0), b.row_id(1));
        assert_eq!(a.row_id(0), a.row_id(2));
        assert_eq!(b.row_id(1), b.row_id(0));
    }
}
