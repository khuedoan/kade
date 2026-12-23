use super::{Command, DirectoryAction, HostTask, Invite, PaneTarget, Service, SessionTabs};
use crate::hosts::HostViewId;
use crate::onboarding::Guide;
use crate::query::{Change, Edit, EditKind, Privacy, Query};
use crate::sidebar::filter::Choice;
use kade_client::PaneId;
use kade_client::connection::hosts::{HostKey, SavedHost};
use kade_client::connection::{Destination, PeerId, RemoteSession};
use kade_client::update::Pending as PendingUpdate;
use kade_config::commands::Builtin;
use kade_paths::directories::Directory;
use kade_protocol::api::client::prompt::PromptAnswer;
use kade_protocol::api::session::SessionView;
use kade_protocol::tunnel::Target as ForwardTarget;
use kade_protocol::{SessionId, WindowId};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

#[derive(Default)]
pub(crate) struct CommandSearch {
    pub hosts: Vec<SavedHost>,
    pub tab_hosts: Vec<TabHost>,
    pub panes: Vec<WindowPane>,
    pub sessions: SessionSearch,
}

#[derive(Default)]
pub(crate) struct SessionSearch {
    pub current_host: String,
    pub other: Vec<WindowSession>,
    pub remote: Vec<RemoteSession>,
}

pub(crate) struct FilePicker {
    pub search: Option<async_channel::Sender<()>>,
    pub paths: Vec<Arc<str>>,
}

impl FilePicker {
    pub(crate) fn items(&self, query: &str) -> PaletteItems<'_> {
        self.matching(query)
            .map(|path| {
                (
                    Command::PreviewHostFile(Arc::clone(path)),
                    path.as_ref(),
                    "",
                )
            })
            .collect()
    }

    pub(crate) fn matching(&self, query: &str) -> impl Iterator<Item = &Arc<str>> {
        self.paths
            .iter()
            .filter(move |path| matches_query(query, [path]))
    }
}

pub(crate) enum PromptSource {
    Action(PendingAction),
    Script(Box<ScriptPrompt>),
}

pub(crate) struct PromptState {
    pub source: PromptSource,
    pub checked: BTreeSet<usize>,
}

type Anchor = gpui::Point<gpui::Pixels>;

#[derive(Clone, Copy)]
pub(crate) struct MenuTab {
    pub(crate) other_host: Option<HostViewId>,
    pub(crate) id: WindowId,
}

impl From<WindowId> for MenuTab {
    fn from(id: WindowId) -> Self {
        Self {
            other_host: None,
            id,
        }
    }
}

pub(crate) enum FindStatus {
    Idle,
    LoadingHistory,
    Searching,
    Matches(usize),
    Failed(String),
}

pub(crate) struct SidebarEntry {
    pub choice: Choice<HostViewId>,
    pub label: String,
    pub icon: &'static str,
}

impl SidebarEntry {
    pub(crate) fn items(entries: &[Self]) -> PaletteItems<'_> {
        entries
            .iter()
            .map(|entry| {
                (
                    Command::SidebarOption(entry.choice),
                    entry.label.as_str(),
                    "",
                )
            })
            .collect()
    }
}

#[derive(Clone, Copy)]
pub(crate) enum NameEntry {
    Session(Option<SessionId>),
    Pane(PaneId),
    Tab(WindowId),
}

pub(crate) enum Confirmation {
    Forget(HostKey, String),
    Revoke(PeerId),
    Restart(PendingUpdate),
}

impl Confirmation {
    pub(crate) fn items(&self) -> PaletteItems<'static> {
        let (cancel, action) = match self {
            Self::Forget(key, _) => (
                (Command::Action(Builtin::RemoteHosts), "Cancel", ""),
                (Command::RemoveSavedHost(key.clone()), forget_scope(key), ""),
            ),
            Self::Revoke(id) => (
                (Command::Devices, "Cancel", ""),
                (Command::RevokeDevice(id.clone()), "Revoke access", ""),
            ),
            Self::Restart(update) => (
                (Command::AnswerServerUpdate(None), "Later", "Esc"),
                (
                    Command::AnswerServerUpdate(Some(update.clone())),
                    "Restart",
                    "",
                ),
            ),
        };
        vec![cancel, action]
    }
}

pub(crate) const fn forget_scope(key: &HostKey) -> &'static str {
    if key.is_shared() {
        "Forget on all devices"
    } else {
        "Forget on this device"
    }
}

#[derive(Clone, Copy)]
pub(crate) enum ConnectionEntry {
    Address,
    Invite,
    Ssh,
}
#[derive(Clone, Copy)]
pub(crate) enum FileEntry {
    Preview,
    Download,
}
#[derive(Clone, Copy)]
pub(crate) enum SessionAction {
    Rename,
    Remove,
}
#[derive(Clone, Copy)]
pub(crate) enum HostAction {
    Open,
    Forget,
}

pub(crate) enum SidebarMenu {
    Tools(PaletteItems<'static>),
    Session {
        other_host: Option<HostViewId>,
        id: SessionId,
    },
}

pub(crate) use CommandPalettePage as Page;

pub(crate) enum CommandPalettePage {
    GettingStarted(Guide),
    Commands(CommandSearch),
    ActionPrompt(PromptState),

    Panes {
        other: Vec<WindowPane>,
    },
    Tabs {
        other: Vec<TabHost>,
        session: Option<SessionId>,
    },

    Sessions(SessionSearch),
    ManageSessions(SessionAction),
    Entry(NameEntry),
    TabSession(SessionTabs),

    Activity,
    MovePane(PaneId),

    Worktrees(Vec<String>),
    Directory {
        action: DirectoryAction,
        listing: Option<Directory>,
    },
    RecentHostPaths(PaneId),
    Services {
        pane: PaneId,
        entries: Vec<Service>,
    },

    TabActions {
        target: MenuTab,
        anchor: Anchor,
    },
    SidebarActions {
        anchor: Anchor,
        menu: SidebarMenu,
    },
    SidebarOptions {
        anchor: Anchor,
        entries: Arc<[SidebarEntry]>,
    },
    PaneActions(Option<Anchor>),

    FindText {
        pane: PaneId,
        status: FindStatus,
    },
    SidebarFilter,

    PortForwards(Option<ForwardTarget>),
    SessionForwards(SessionId),
    FilePath(FileEntry),
    FileLinks(FilePicker),

    Devices(Vec<PeerId>),
    Share {
        invite: Option<Invite>,
        show_qr: bool,
    },
    Answer(Confirmation),
    Connect(ConnectionEntry),
    Hosts(HostAction, Vec<SavedHost>),
}

impl Default for Page {
    fn default() -> Self {
        Self::Commands(CommandSearch::default())
    }
}

impl Page {
    pub(crate) fn placeholder(&self) -> &'static str {
        match self {
            Self::ActionPrompt(_) => "Enter a value or filter choices…",
            Self::GettingStarted(guide) => guide.placeholder(),
            Self::Commands(_) => "Find commands, tabs, panes, or hosts…",

            Self::Panes { .. } => "Find a pane…",
            Self::Tabs { .. } | Self::MovePane(_) => "Find a tab…",

            Self::Sessions(_)
            | Self::ManageSessions(SessionAction::Rename)
            | Self::TabSession(_) => "Find a session…",
            Self::ManageSessions(SessionAction::Remove) => "Select an empty session to remove…",
            Self::Entry(NameEntry::Session(_)) => "Session name…",

            Self::Activity => "Find activity…",
            Self::Entry(NameEntry::Pane(_)) => "Pane label (leave empty to reset)…",

            Self::Worktrees(_) => "Find a Git worktree…",
            Self::Directory {
                action: DirectoryAction::Insert(_),
                ..
            } => "Find a file or folder on this host…",
            Self::Directory { .. } => "Filter folders or enter an absolute path…",
            Self::RecentHostPaths(_) => "Find a recent path on this host…",
            Self::Services { .. } => "Find a service by port or process…",

            Self::Entry(NameEntry::Tab(_)) => "Tab name…",
            Self::TabActions { .. } => "Tab actions",
            Self::SidebarActions { .. } => "Sidebar actions",
            Self::SidebarOptions { .. } => "Machines and filters",
            Self::PaneActions(_) => "Pane actions",

            Self::FindText { .. } => "Find terminal text…",
            Self::SidebarFilter => "Filter machines and tabs…",

            Self::PortForwards(_) => "Host port or socket name…",
            Self::SessionForwards(_) => "Filter this session’s forwards…",
            Self::FilePath(_) => "Absolute host file path…",
            Self::FileLinks(_) => "Find a visible file…",

            Self::Devices(_) => "Find a device by public key…",
            Self::Answer(_) | Self::Share { .. } => "",
            Self::Connect(ConnectionEntry::Address) => "Host public key or private address",
            Self::Connect(ConnectionEntry::Invite) => "kadepair1.eyJpZCI6…",
            Self::Connect(ConnectionEntry::Ssh) => "alice@example.com",
            Self::Hosts(HostAction::Open, _) => "Find a machine…",
            Self::Hosts(HostAction::Forget, _) => "Select a machine to forget…",
        }
    }
}

pub(crate) struct PendingAction {
    pub name: String,
    pub pane: Option<PaneId>,
    pub args: BTreeMap<String, kade_config::Argument>,
}

pub(crate) struct ScriptPrompt {
    pub prompt: kade_config::Prompt,
    pub after_consent: Option<kade_config::Prompt>,
    pub reply: async_channel::Sender<PromptAnswer>,
}

impl Drop for ScriptPrompt {
    fn drop(&mut self) {
        self.reply.close();
    }
}

/// Each row has an action, a label, and a shortcut or detail.
pub(crate) type PaletteItems<'label> = Vec<(Command, &'label str, &'label str)>;

#[derive(Default)]
pub(crate) struct Palette {
    pub page: Page,
    pub load: Option<gpui::Task<()>>,
    pub host_task: HostTask,
    pub query: Query,
    pub selected: usize,
    pub target: Option<Command>,
    pub scroll: gpui::UniformListScrollHandle,
    pub notice: Option<String>,
}

pub(crate) struct TabHost {
    pub view: HostViewId,
    pub host: String,
    pub location: String,
}

pub(crate) struct WindowSession {
    pub view: HostViewId,
    pub session: SessionView,
    pub host: String,
}

pub(crate) struct WindowPane {
    pub target: PaneTarget,
    pub label: String,
    pub detail: String,
}

pub(crate) struct CommandPaletteSelector<'a, T> {
    pub values: &'a [T],
    pub name: fn(&T) -> &str,
    pub subtitle: fn(&T) -> &str,
}

impl<'a, T> CommandPaletteSelector<'a, T> {
    pub(crate) fn items(self, query: &str, apply: impl Fn(&T) -> Command) -> PaletteItems<'a> {
        self.values
            .iter()
            .filter_map(|value| {
                let name = (self.name)(value);
                let subtitle = (self.subtitle)(value);
                matches_query(query, [name, subtitle]).then(|| (apply(value), name, subtitle))
            })
            .collect()
    }
}

pub(crate) fn matches_query<const N: usize>(query: &str, fields: [&str; N]) -> bool {
    if query.is_empty() {
        return true;
    }

    let fields = fields.map(str::to_lowercase);
    query
        .split_whitespace()
        .all(|word| fields.iter().any(|field| field.contains(word)))
}

impl Palette {
    pub(crate) fn new(mode: Page) -> Self {
        Self {
            page: mode,
            ..Default::default()
        }
    }

    pub(crate) const fn pane_menu(&self) -> bool {
        matches!(self.page, Page::PaneActions(Some(_)))
    }

    pub(crate) const fn has_query(&self) -> bool {
        !matches!(self.page, Page::Answer(_) | Page::Share { .. })
    }

    pub(crate) const fn anchor(&self) -> Option<Anchor> {
        match &self.page {
            Page::TabActions { anchor, .. }
            | Page::SidebarOptions { anchor, .. }
            | Page::SidebarActions { anchor, .. } => Some(*anchor),
            Page::PaneActions(anchor) if !self.query.is_composing() => *anchor,
            _ => None,
        }
    }

    /// A closed target has no replacement, even if its old row is still present.
    pub(crate) fn selected_row(&self, items: &[(Command, &str, &str)]) -> Option<usize> {
        match &self.target {
            Some(target) => items.iter().position(|(cmd, ..)| cmd == target),
            None => Some(self.selected.min(items.len().checked_sub(1)?)),
        }
    }

    pub(crate) fn select(&mut self, index: usize, target: Option<Command>) {
        if matches!(self.page, Page::Activity) && self.target != target {
            self.notice = None;
        }

        self.selected = index;
        self.target = target;
        self.scroll_to_selection();
    }

    pub(super) fn scroll_to_selection(&self) {
        self.scroll
            .scroll_to_item(self.selected, gpui::ScrollStrategy::Nearest);
    }

    pub(crate) fn script_prompt(&self) -> Option<&ScriptPrompt> {
        match &self.page {
            Page::ActionPrompt(PromptState {
                source: PromptSource::Script(script),
                ..
            }) => Some(script),
            _ => None,
        }
    }

    pub(crate) const fn pending_action(&self) -> Option<&PendingAction> {
        match &self.page {
            Page::ActionPrompt(PromptState {
                source: PromptSource::Action(action),
                ..
            }) => Some(action),
            _ => None,
        }
    }

    pub(crate) fn insert_query_text(&mut self, text: &str) -> bool {
        let changed = self.edit_query(Edit::Commit { range: None, text });
        if changed {
            self.query.end_typing();
        }
        changed
    }

    pub(crate) const fn privacy(&self) -> Privacy {
        if self.connection_input() || self.answering() {
            Privacy::Private
        } else {
            Privacy::Normal
        }
    }

    pub(crate) fn edit_query(&mut self, edit: Edit<'_>) -> bool {
        use kade_protocol::api::client::prompt;
        use kade_protocol::api::client::prompt::MAX_INPUT_BYTES;

        if matches!(edit, Edit::Delete(_)) && !self.answering() && self.masks_input() {
            self.query.select_all();
        }
        let (mut range, text, kind) = match self.query.edit(edit) {
            None => return false,
            Some(Change::Restored) => {
                self.query_changed();
                return true;
            }
            Some(Change::Replace { range, text, kind }) => (range, text, kind),
        };

        let line;
        let text = if kind == EditKind::Paste && !self.answering() {
            if self.connection_input() {
                text.trim()
            } else {
                line = text
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .filter(|c| !c.is_control())
                    .collect::<String>();
                if line.is_empty() {
                    return false;
                }
                &line
            }
        } else {
            text.as_ref()
        };

        let new_len = self.query.as_str().len() - range.len() + text.len();
        if self.script_prompt().is_some()
            && (!prompt::valid_input(text) || new_len > MAX_INPUT_BYTES)
        {
            self.notice = Some(format!(
                "Use a single line of at most {MAX_INPUT_BYTES} bytes."
            ));
            return false;
        }

        if self.answering() {
            return !text.chars().any(char::is_control)
                && new_len < 8192
                && self.query.replace(range, text, kind, Privacy::Private);
        }
        if self.connection_input()
            && (!text.is_ascii()
                || text.bytes().any(|byte| byte.is_ascii_control())
                || new_len > Destination::MAX_BYTES)
        {
            let changed = !self.query.is_empty();
            self.query = Query::default();
            self.query_changed();
            self.notice = Some("Use a single line of text.".into());
            return changed;
        }

        if text.chars().any(char::is_control) {
            return false;
        }
        let secret = self.masks_input();
        if secret && text.is_empty() {
            range = 0..self.query.as_str().len();
        }
        let editing_secret = secret && range.len() != self.query.as_str().len();
        let changed = self.query.replace(range, text, kind, self.privacy());
        if editing_secret && !self.masks_input() {
            self.query = Query::default();
        }
        if changed {
            self.query_changed();
        }
        changed
    }

    fn query_changed(&mut self) {
        match &mut self.page {
            Page::PaneActions(anchor) => *anchor = None,
            Page::ActionPrompt(_) | Page::Connect(_) => self.notice = None,
            _ => {}
        }

        self.select(0, None);
    }
}

pub(crate) fn matching_builtins(query: &str) -> impl Iterator<Item = Builtin> {
    Builtin::ALL.iter().copied().filter(move |&action| {
        if action == Builtin::OpenCommandPalette {
            return false;
        }

        let name = action.label().to_lowercase();
        query.split_whitespace().all(|word| {
            name.contains(word)
                || (word.len() >= 2 && action.keywords().iter().any(|term| term.contains(word)))
        })
    })
}

#[cfg(test)]
mod search_tests {
    use super::*;
    use crate::hosts::preferences::test_host;
    use crate::session::{test_session, test_tab};
    #[test]
    fn lean_picker_traces() {
        let tab = |id: u8| test_tab(&id.to_string());

        for line in include_str!("../../tests/fixtures/picker.tsv").lines() {
            let [rows, chosen, position] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let chosen = chosen.parse::<u8>().unwrap();
            let position = (position != "-").then(|| position.parse().unwrap());

            for mode in 0..9 {
                let command = |id| match mode {
                    0 => Command::OpenTab(tab(id)),
                    1 => Command::MovePane {
                        source: crate::test_pane(42),
                        target: tab(id),
                    },
                    2 => Command::FocusPane(PaneTarget::Attached(crate::test_pane(
                        usize::from(id) + 1,
                    ))),
                    3 => Command::OpenSavedHost(test_host(id, "Same host").key),
                    4 => Command::RemoveSavedHost(test_host(id, "Same host").key),
                    5 => Command::BrowseSession(test_session(&id.to_string())),
                    6 => Command::DeleteSession(test_session(&id.to_string())),
                    7 => Command::EditSession(test_session(&id.to_string())),
                    _ => Command::BrowseRemoteSession {
                        host: Arc::new(test_host(id, "Same host")),
                        session: test_session("same-id"),
                    },
                };

                let palette = Palette {
                    target: Some(command(chosen)),
                    selected: usize::from(chosen),
                    ..Default::default()
                };
                let items: Vec<_> = rows
                    .bytes()
                    .filter(|b| *b != b'-')
                    .map(|b| (command(b - b'0'), "Same title", ""))
                    .collect();

                for count in 0..=items.len() {
                    assert_eq!(
                        palette.selected_row(&items[..count]),
                        position.filter(|row| *row < count),
                        "{line}, {count} rows, mode {mode}"
                    );
                }
            }
        }
    }

    #[test]
    fn undo_keeps_the_path_that_the_field_opened_with() {
        use crate::query::HistoryStep;

        let mut palette = Palette::new(Page::FilePath(FileEntry::Preview));
        assert!(palette.insert_query_text("/tmp/a"));
        for text in ["b", "c"] {
            assert!(palette.edit_query(Edit::Commit { range: None, text }));
        }
        assert!(palette.edit_query(Edit::History(HistoryStep::Undo)));
        assert_eq!(palette.query.as_str(), "/tmp/a");
    }

    #[test]
    fn only_text_changes_restart_a_search() {
        use crate::query::Motion;
        let mut picker = Palette::new(Page::Sessions(SessionSearch::default()));
        assert!(picker.insert_query_text("são"));
        picker.select(1, Some(Command::BrowseSession(test_session("second"))));
        assert!(!picker.edit_query(Edit::Delete(Motion::Right)));

        picker.query.select_all();
        assert!(!picker.insert_query_text("são"));
        assert!(picker.query.selection().is_empty());
        assert_eq!(picker.selected, 1);
        assert!(picker.target.is_some());

        assert!(picker.edit_query(Edit::Delete(Motion::Left)));
        assert_eq!(picker.selected, 0);
        assert!(picker.target.is_none());
        assert_eq!(picker.query.as_str(), "sã");
    }

    #[test]
    fn words_can_match_different_fields_in_any_order() {
        let fields = ["Build machine", "Release candidate"];

        for query in ["", "release", "candidate  build", "machine\trel"] {
            assert!(matches_query(query, fields), "{query}");
        }

        assert!(!matches_query("release missing", fields));
    }

    #[test]
    fn common_terms_find_actions_without_changing_their_names() {
        for (query, name) in [
            ("Quick Look", Builtin::PreviewFile),
            ("peek", Builtin::TabOverview),
            ("localhost", Builtin::ForwardTcpPortOrSocket),
            ("open folder", Builtin::GoToDirectory),
        ] {
            assert!(
                matching_builtins(&query.to_lowercase()).any(|item| item == name),
                "{query}"
            );
        }
    }
}
