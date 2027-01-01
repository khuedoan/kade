//! Block placement, session membership and window history for one server.

pub(crate) mod close_replay;
mod creation;
pub(crate) use creation::BuildTarget;
mod directory;
mod focus;
pub(crate) mod launch;
mod membership;
mod placement;
pub(crate) use placement::MovePane;
mod queries;
mod receipts;
mod selection;
mod service;
mod store;
mod swap;
pub(crate) use swap::SwapPanes;
pub(crate) mod terminal;
pub(crate) mod undo;
mod undo_block;
mod wait;
mod window_registry;
pub(crate) mod windows;

use crate::activity::ActivityChange;
use crate::blocks::Service;
use crate::blocks::terminal::{Finished, TerminalProcess};
use crate::events::Events;
use crate::persistence::Store;
use crate::persistence::checkpoints::DirectoryCheckpoints;
use crate::programs::RestartRules;
use crate::shell::LoginEnvironment;
pub(crate) use focus::{Focus, FocusStep};
use kade_config::{Config, HostTabLimit, SessionLimit, SessionTabLimit, TerminalLimit};
use kade_protocol::api::block::{Program, TerminalBinding};
use kade_protocol::api::catalog::{CatalogVersion, FocusRequest};
use kade_protocol::api::window::{FileWindow, SplitPolicy, WindowView};
use kade_session::{BlockId, BlockRegistry, BootId, RegisteredTerminal};
pub(crate) use service::CreateService;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
pub(crate) use store::StopCondition;

pub(crate) struct Sessions {
    storage: store::SessionStore,
    events: Arc<Events>,
    activity_change: Arc<ActivityChange>,
    epoch: BootId,
    store: Option<Store>,
    directories: DirectoryCheckpoints,
    rules: RestartRules,
    login_environment: Arc<LoginEnvironment>,
    socket: PathBuf,
    stopping: Arc<AtomicBool>,
}

#[derive(PartialEq, Eq)]
struct HostSettings {
    restore_scrollback: bool,
    undo_seconds: u16,
    max_sessions: SessionLimit,
    max_tabs: HostTabLimit,
    max_tabs_per_session: SessionTabLimit,
    max_terminals: TerminalLimit,
    split_policy: SplitPolicy,
    initial_directory: Option<PathBuf>,
    startup_command: Option<Program>,
}

impl From<Config> for HostSettings {
    fn from(config: Config) -> Self {
        let workspace = config.workspace;
        Self {
            restore_scrollback: workspace.restore_scrollback,
            undo_seconds: workspace.undo_seconds,
            max_sessions: workspace.max_sessions,
            max_tabs: workspace.max_tabs,
            max_tabs_per_session: workspace.max_tabs_per_session,
            max_terminals: workspace.max_terminals,
            split_policy: workspace.split_policy(),
            initial_directory: config.terminal.initial_directory.map(PathBuf::from),
            startup_command: config.terminal.startup_command,
        }
    }
}

type RunningTerminal = RegisteredTerminal<Arc<TerminalProcess>>;

#[derive(Clone)]
pub(crate) struct Workspace {
    settings: Arc<HostSettings>,
    pub(crate) blocks: BlockRegistry<Arc<TerminalProcess>, Service>,
    pub(crate) completed: VecDeque<(TerminalBinding, Arc<Finished>)>,

    pub(crate) version: CatalogVersion,
    pub(crate) focus: Option<FocusRequest>,
    pub(crate) directory: directory::SessionDirectory,
    pub(crate) file_windows: Vec<FileWindow>,

    pub(crate) undo: Vec<undo::UndoEntry>,
    close_replay: Arc<close_replay::CloseReplay>,
}

impl Workspace {
    fn new(id: BootId, settings: Arc<HostSettings>) -> Self {
        Self {
            settings,
            blocks: BlockRegistry::new(id),
            completed: VecDeque::new(),
            version: CatalogVersion {
                epoch: id,
                revision: 0,
            },
            focus: None,
            directory: directory::SessionDirectory::default(),
            file_windows: Vec::new(),
            undo: Vec::new(),
            close_replay: Arc::default(),
        }
    }
}

impl Workspace {
    fn remove_from_layout(tab: &mut WindowView, block: BlockId) -> bool {
        if tab.layout.blocks.contains(&block) {
            let Some(remaining) = tab.layout.visible(|id| *id != block) else {
                return false;
            };
            tab.layout = remaining;
        }
        true
    }
}
