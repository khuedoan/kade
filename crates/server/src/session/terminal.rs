use crate::blocks::Service;
use crate::blocks::terminal::{self, Job, PendingProcess, ProcessEvent, TerminalProcess};
use crate::programs::{Controls, Resume};
use crate::session::{Sessions, Workspace};
use crate::{Error, Result, shell};
use kade_protocol::api::activity::HostNotice;
use kade_protocol::api::block::{LaunchOptions, Program, TerminalBinding};
use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::names::valid_pane_label;
use kade_protocol::terminal::valid_name;
use kade_protocol::tunnel::SSH_AGENT_SOCKET;
use kade_session::terminal::Grid;
use kade_session::{
    BlockId, BlockRegistry, BootId, NewTerminal, Presence, ProcessId, ProcessRef, SessionId,
    SessionScope,
};
use portable_pty::CommandBuilder;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Weak};

pub(crate) struct LivePane {
    pub(crate) binding: TerminalBinding,
    pub(crate) shell: Arc<TerminalProcess>,
}

#[derive(Default)]
pub(super) struct PaneCommand {
    pub(super) grid: Option<Grid>,
    pub(super) cwd: Option<PathBuf>,
    pub(super) job: Option<(Job, Program)>,
    pub(super) options: LaunchOptions,
}

pub(super) struct PaneLaunch {
    binding: TerminalBinding,
    command: PaneCommand,
    scrollback: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LaunchFocus {
    Request,
    Attached,
    NewWindow,
    Preserve,
}

#[must_use = "Drop stops the unpublished process"]
pub(super) struct PendingPane {
    binding: TerminalBinding,
    scope: SessionScope,
    label: Option<String>,
    focus: LaunchFocus,
    process: PendingProcess,
}

impl PendingPane {
    pub(super) const fn binding(&self) -> &TerminalBinding {
        &self.binding
    }

    pub(super) const fn scope(&self) -> SessionScope {
        self.scope
    }

    pub(super) const fn focus(&self) -> LaunchFocus {
        self.focus
    }

    pub(super) const fn process(&self) -> &Arc<TerminalProcess> {
        self.process.process()
    }

    pub(super) fn register(
        &self,
        blocks: &mut BlockRegistry<Arc<TerminalProcess>, Service>,
        after: Option<BlockId>,
    ) -> Result<()> {
        let terminal = NewTerminal {
            binding: self.binding.clone(),
            scope: self.scope,
            label: self.label.clone(),
            after,
        };
        blocks.insert_terminal(terminal, Arc::clone(self.process()))?;
        Ok(())
    }

    pub(super) fn publish(self) {
        self.process.publish();
    }
}

impl PaneCommand {
    pub(super) fn bind(self, boot: BootId, name: String) -> Result<PaneLaunch> {
        if !valid_name(&name) {
            return Err(Error::Invalid("terminal name"));
        }
        if !valid_pane_label(self.options.label.as_deref()) {
            return Err(Error::Invalid("pane label"));
        }
        if self.options.keep_open && self.job.is_none() {
            return Err(Error::Unsupported("Keep-open requires a command"));
        }

        for (key, value) in &self.options.env {
            if !key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
                || !key.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
                || value.contains('\0')
            {
                return Err(Error::Invalid("environment variable"));
            }

            if matches!(
                key.as_str(),
                "KADE_SOCKET"
                    | "KADE_BLOCK"
                    | "KADE_TERMINAL"
                    | "KADE_SSH_AUTH_SOCK"
                    | "OSC7577_TOKEN"
            ) {
                return Err(Error::Environment(key.to_owned()));
            }
        }

        Ok(PaneLaunch {
            binding: binding(boot, BlockId(crate::fresh_id()), name),
            command: self,
            scrollback: None,
        })
    }
}

fn binding(boot: BootId, block: BlockId, name: String) -> TerminalBinding {
    TerminalBinding {
        name,
        process: ProcessRef {
            boot,
            block,
            process: ProcessId(crate::fresh_id()),
        },
    }
}

impl PaneLaunch {
    pub(super) fn restore(
        boot: BootId,
        block: BlockId,
        name: String,
        cwd: Option<PathBuf>,
        label: Option<String>,
        scrollback: Option<String>,
    ) -> Self {
        Self {
            binding: binding(boot, block, name),
            command: PaneCommand {
                cwd,
                options: LaunchOptions {
                    label,
                    ..LaunchOptions::default()
                },
                ..PaneCommand::default()
            },
            scrollback,
        }
    }

    pub(super) const fn binding(&self) -> &TerminalBinding {
        &self.binding
    }

    pub(super) fn inherit_directory(&mut self, directory: Option<&Path>) {
        if self.needs_directory() {
            self.command.cwd = directory.map(Path::to_path_buf);
        }
    }

    pub(super) const fn needs_directory(&self) -> bool {
        self.command.cwd.is_none()
    }
}

fn program_command(program: &Program, cwd: Option<&Path>) -> CommandBuilder {
    let mut command = CommandBuilder::new(program.executable());
    command.args(program.arguments());
    if let Some(cwd) = cwd {
        command.cwd(cwd);
    }

    command
}

fn shell_command(
    name: &str,
    command: Option<CommandBuilder>,
    cwd: Option<&Path>,
    socket: &Path,
) -> CommandBuilder {
    let mut command = command.unwrap_or_else(|| shell::interactive(cwd));
    shell::terminal_environment(&mut command, name);
    command.env("KADE_SOCKET", socket);
    command.env(
        "KADE_SSH_AUTH_SOCK",
        socket.with_file_name(SSH_AGENT_SOCKET),
    );

    command.env_remove("OSC7577_TOKEN");

    command
}

pub(crate) fn working_directory(session: &TerminalProcess) -> Option<PathBuf> {
    session
        .directory()
        .filter(|path| path.to_str().is_some() && path.is_dir())
}

pub(super) fn inherited_directory(session: &TerminalProcess) -> Option<PathBuf> {
    session
        .directory()
        .filter(|path| path.to_str().is_some() && shell::check_directory(path).is_ok())
}

impl Workspace {
    pub(super) fn directory_source(
        &self,
        session: Option<SessionId>,
        source: Option<ProcessRef>,
    ) -> Result<Option<Arc<TerminalProcess>>> {
        let Some(source) = source else {
            return Ok(None);
        };
        let shell = self.visible_terminal(source)?;
        Ok((shell.scope.id() == session).then(|| Arc::clone(&shell.value)))
    }
}

impl Sessions {
    pub(crate) fn rename_pane(
        &self,
        terminal: &ProcessRef,
        label: Option<String>,
    ) -> Result<CatalogVersion> {
        if !valid_pane_label(label.as_deref()) {
            return Err(Error::Invalid("pane label"));
        }

        let committed = self.transact(|edit, _| edit.rename_pane(terminal, label))?;
        Ok(committed.version)
    }

    pub(super) fn start_pane(
        self: &Arc<Self>,
        launch: PaneLaunch,
        scope: SessionScope,
        restart: Option<CommandBuilder>,
    ) -> Result<PendingPane> {
        let process = self.spawn_pane(&launch, restart)?;
        let focus = match launch.command.options.focus {
            Some(true) => LaunchFocus::Request,
            Some(false) => LaunchFocus::Preserve,
            None if launch.command.grid.is_some() => LaunchFocus::Attached,
            None => LaunchFocus::NewWindow,
        };
        Ok(PendingPane {
            binding: launch.binding,
            scope,
            label: launch.command.options.label,
            focus,
            process,
        })
    }

    fn spawn_pane(
        self: &Arc<Self>,
        launch: &PaneLaunch,
        restart: Option<CommandBuilder>,
    ) -> Result<PendingProcess> {
        if self.stopping.load(Ordering::Relaxed) {
            return Err(Error::Stopping);
        }
        let name = launch.binding.name.as_str();
        let address = launch.binding.process;
        let command = &launch.command;
        let settings = Arc::clone(&self.read().settings);
        let cwd = command.cwd.as_deref().or_else(|| {
            settings
                .initial_directory
                .as_deref()
                .filter(|dir| shell::check_directory(dir).is_ok())
        });
        let job = command.job.as_ref().map(|(kind, _)| {
            if command.options.keep_open {
                Job::KeepOpen
            } else {
                *kind
            }
        });

        let program = command
            .job
            .as_ref()
            .map(|(_, program)| program)
            .or(settings.startup_command.as_ref());
        let direct_program = program.filter(|_| restart.is_none());

        let spawn = |command| -> Result<PendingProcess> {
            let mut command = shell_command(name, command, cwd, &self.socket);
            command.env("KADE_BLOCK", address.block.to_string());
            let private_lookup = direct_program
                .filter(|_| !launch.command.options.env.contains_key("PATH"))
                .map(Program::executable)
                .and_then(|exe| self.login_environment.apply(&mut command, exe));
            let controls = self.program_controls(address.block, job, &mut command);

            for (key, value) in &launch.command.options.env {
                // portable-pty selects the default executable from SHELL at spawn time.
                if key == "SHELL" && command.is_default_prog() {
                    continue;
                }
                command.env(key, value);
            }

            let weak = Arc::downgrade(self);
            let workspace = Weak::clone(&weak);
            let activity_change = Arc::clone(&self.activity_change);
            let events = Arc::clone(&self.events);
            let pane = name.to_owned();

            let spawned = TerminalProcess::spawn(
                command,
                controls,
                launch.command.grid.unwrap_or(Grid::INITIAL),
                job.or_else(|| settings.startup_command.as_ref().map(|_| Job::Foreground)),
                launch.scrollback.as_deref(),
                move |event| match event {
                    ProcessEvent::Status => activity_change.notify(),
                    ProcessEvent::Notice(notice) => activity_change.notice(HostNotice {
                        pane: pane.clone(),
                        address,
                        notice: notice.clone(),
                    }),
                    event => {
                        let session = workspace
                            .upgrade()
                            .and_then(|sessions| sessions.read().pane_session(address));
                        events.terminal(&pane, address, session, event);
                    }
                },
                move || {
                    if let Some(workspace) = weak.upgrade() {
                        workspace.exited(address);
                    }
                },
            );
            let spawned = match private_lookup {
                Some(lookup) => spawned.map_err(|error| lookup.redact(error)),
                None => spawned,
            };
            Ok(spawned?)
        };

        if let Some(program) = restart {
            return spawn(Some(program)).or_else(|error| {
                tracing::warn!(block = %address.block, code = ?error.code(), "Cannot restart the program. Starting the default shell");
                spawn(None)
            });
        }
        spawn(program.map(|program| program_command(program, cwd)))
    }

    fn program_controls(
        &self,
        block: BlockId,
        job: Option<Job>,
        command: &mut CommandBuilder,
    ) -> Controls {
        let resume = self.store.as_ref().filter(|_| job.is_none()).map(|store| {
            let resume = Resume::new(store.clone(), block, Arc::clone(&self.login_environment));
            command.env("OSC7577_TOKEN", &resume.token);
            resume
        });
        Controls::new(resume, Arc::clone(&self.stopping))
    }

    pub(super) fn clear_resume(&self, block: BlockId) {
        if let Some(store) = &self.store
            && let Err(error) = store.clear(block, None)
        {
            tracing::warn!(%block, reason = error.as_ref(), "Cannot clear the terminal resume record");
        }
    }
}

pub(super) struct Exited {
    pub(super) interactive: bool,
    pub(super) was_placed: bool,
    pub(super) presence: Presence,
    pub(super) binding: TerminalBinding,
}

impl Workspace {
    pub(super) fn process_exited(&mut self, address: ProcessRef) -> Option<Exited> {
        let terminal = self.blocks.remove(address)?;
        let binding = terminal.binding;
        let shell = terminal.value;
        if self
            .focus
            .as_ref()
            .is_some_and(|request| request.block_id == address.block)
        {
            self.focus = None;
        }

        if !shell.is_interactive()
            && let Some(finished) = shell.finished()
        {
            self.completed.push_back((binding.clone(), finished));
            if self.completed.len() > terminal::RETAINED_JOBS {
                self.completed.pop_front();
            }
        }

        let emptied = match terminal.presence {
            Presence::Held(group) if self.blocks.held(group).next().is_none() => Some(group),
            _ => None,
        };
        self.undo
            .retain_mut(|entry| entry.remove_block(address.block, emptied));
        let mut windows = self.directory.to_vec();
        let was_placed = windows
            .iter()
            .any(|tab| tab.layout.blocks.contains(&address.block));
        windows.retain_mut(|entry| Self::remove_from_layout(entry, address.block));
        self.directory.replace_windows(windows);

        Some(Exited {
            interactive: shell.is_interactive(),
            was_placed,
            presence: terminal.presence,
            binding,
        })
    }
}
