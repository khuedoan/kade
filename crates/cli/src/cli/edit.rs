//! Translate CLI edits to a single workspace operation.

use super::targets::Targets;
use super::{Destination, control, launch, list, stream};
use anyhow::{Context as _, Result, ensure};
use clap::{Subcommand, ValueEnum};
use kade_client::api::{close_id, request_id, session_id};
use kade_protocol::api::block::PlacedPane;
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, SessionRequest, TerminalRequest, WindowRequest,
};
use kade_protocol::api::session::{InitialWindow, SessionClose, UndoSelector};
use kade_protocol::api::window::{
    MoveDestination, MoveFocus, MoveSource, MoveSplit, PanePercent, PanePlacement, SplitAnchor,
    SplitAxis, SplitRatio, SplitResize, SplitSide, WindowCloseGuard,
};
use kade_protocol::terminal::Claim;
use kade_protocol::{ProcessRef, RequestId, SessionId, WindowId};

#[derive(Subcommand)]
pub(crate) enum Session {
    /// List named sessions.
    List(list::Format),
    /// Show the windows and blocks in a session.
    Inspect {
        session: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Create a session and start any initial windows in one operation.
    New {
        name: Option<String>,
        /// Use this session ID for an exact retry.
        #[arg(long)]
        id: Option<SessionId>,
        /// Set an initial terminal or split layout as a JSON object. Repeat for each window.
        #[arg(long = "window", value_name = "JSON", value_parser = initial_window)]
        windows: Vec<InitialWindow>,
    },
    /// Rename a session or rename the current session.
    #[command(allow_missing_positional = true)]
    Rename {
        #[arg(required_unless_present = "current", conflicts_with = "current")]
        id: Option<String>,
        #[arg(long)]
        current: bool,
        name: String,
    },
    /// Delete an empty session.
    Delete { id: String },
    /// Close the session and its windows.
    Close { id: String },
    /// Reopen a closed session.
    Undo { id: String },
    /// Move a session before another session or to the end.
    Order {
        id: String,
        #[arg(long, value_name = "SESSION")]
        before: Option<String>,
    },
}

impl Session {
    pub(super) fn run(self, destination: &Destination) -> Result<()> {
        let mut names = Targets::new(destination);
        let command = match self {
            Self::Inspect { session, json } => {
                return super::inspect::session(destination, session.as_deref(), json);
            }
            Self::List(format) => return list::sessions(destination, format),
            Self::New {
                name,
                id,
                mut windows,
            } => {
                for window in &mut windows {
                    match window {
                        InitialWindow::Terminal { cwd, .. } => {
                            launch::initial_directory(destination, cwd)?;
                        }
                        InitialWindow::Layout { layout, .. } => {
                            launch::initial_directories(destination, layout)?;
                        }
                    }
                }
                let command = ApiRequest::Session(SessionRequest::Create {
                    id: id.unwrap_or_else(session_id),
                    name,
                    initial_windows: windows,
                });
                let receipt = destination.request(&command)?.session_creation()?;
                return super::print_api(&receipt);
            }
            Self::Rename { id, name, .. } => {
                let id = if let Some(id) = id {
                    names.session(&id)?
                } else {
                    let block = destination
                        .current_block()?
                        .context("Run inside a Kade block")?;
                    names
                        .resource(block)?
                        .session
                        .context("The current block belongs to no named session")?
                };
                ApiRequest::Session(SessionRequest::Rename { id, name })
            }
            Self::Delete { id } => ApiRequest::Session(SessionRequest::Delete {
                id: names.session(&id)?,
            }),
            Self::Close { id } => {
                let selection = SessionClose {
                    id: names.session(&id)?,
                    close: close_id(),
                    at: names.snapshot()?.catalog.version,
                };
                destination.host().close_selected_session(selection, None)?;
                return Ok(());
            }
            Self::Undo { id } => {
                let selection = stream::closed_session(destination, &id)?;
                let reply = destination.host().undo_session(selection, None)?;
                return super::print_api(&reply);
            }
            Self::Order { id, before } => ApiRequest::Session(SessionRequest::Move {
                id: names.session(&id)?,
                before: before
                    .as_deref()
                    .map(|target| names.session(target))
                    .transpose()?,
            }),
        };
        stream::request(destination, &command)
    }
}

fn initial_window(value: &str) -> Result<InitialWindow, serde_json::Error> {
    serde_json::from_str(value)
}

#[derive(Subcommand)]
pub(crate) enum Window {
    /// List all windows or the windows in a session.
    List {
        #[arg(long)]
        session: Option<String>,
        #[command(flatten)]
        format: list::Format,
    },
    /// Show a window and its blocks. The default is the current window.
    Inspect {
        window: Option<String>,
        #[arg(short, long)]
        session: Option<String>,
        #[arg(long)]
        json: bool,
    },
    /// Open a window with a shell, command or split layout.
    New(Box<NewWindow>),
    /// Split the current block or a specific block.
    Split(launch::Split),
    /// Select a window without changing its focused block or zoom.
    Focus { id: String },
    /// Set the title.
    Rename { id: String, name: String },
    /// Close one or more windows as a group.
    Close {
        #[arg(required = true, value_name = "WINDOW")]
        ids: Vec<String>,
    },
    /// Reopen a closed window.
    Undo { id: WindowId },
    /// Assign windows to a session or use --none to remove the assignment.
    Session {
        #[arg(long)]
        none: bool,
        #[arg(required = true, value_name = "SESSION_OR_WINDOW")]
        targets: Vec<String>,
    },
    /// Move windows before a window in a selected session or to the end.
    Move {
        #[arg(required = true, value_name = "WINDOW")]
        ids: Vec<String>,
        #[arg(long, value_name = "WINDOW")]
        before: Option<String>,
    },
    /// Give each side of each split equal space.
    Balance { id: String },
    /// Adjust the size of a block by a signed number of percentage points.
    Resize {
        id: String,
        block: String,
        #[arg(allow_negative_numbers = true)]
        amount: i8,
    },
    /// Set the divider between two blocks.
    ResizeDivider {
        id: String,
        first: String,
        second: String,
        #[arg(value_parser = divider_percent)]
        percent: SplitRatio,
    },
}

impl Window {
    pub(super) fn run(self, destination: &Destination) -> Result<()> {
        let mut names = Targets::new(destination);
        let command = match self {
            Self::Inspect {
                window,
                session,
                json,
            } => {
                return super::inspect::window(
                    destination,
                    window.as_deref(),
                    session.as_deref(),
                    json,
                );
            }
            Self::List { session, format } => {
                return list::windows(destination, session.as_deref(), format);
            }
            Self::New(window) => return window.run(destination),
            Self::Split(split) => return split.run(destination),
            Self::Focus { id } => ApiRequest::Window(WindowRequest::Focus {
                window: names.window(&id)?,
            }),
            Self::Rename { id, name } => ApiRequest::Window(WindowRequest::Rename {
                id: names.window(&id)?,
                name: (!name.is_empty()).then_some(name),
            }),
            Self::Close { ids } => {
                let command = ApiRequest::Window(WindowRequest::Close {
                    guard: WindowCloseGuard::Selection,
                    selection: names.windows(ids)?,
                    client: None,
                    close: close_id(),
                    at: names.snapshot()?.catalog.version,
                });
                destination.request(&command)?.closed()?;
                return Ok(());
            }
            Self::Undo { id } => return destination.undo(UndoSelector::Window(id)),
            Self::Session { none, targets } => {
                let mut targets = targets.into_iter();
                let session = if none {
                    None
                } else {
                    targets
                        .next()
                        .map(|name| names.session(&name))
                        .transpose()?
                };
                ensure!(targets.len() > 0, "Specify at least one window");
                let ids = names.windows(targets)?;
                ApiRequest::Window(WindowRequest::Transfer {
                    selection: ids,
                    session,
                })
            }
            Self::Move { ids, before } => {
                let selection = names.windows(ids)?;
                let before = before
                    .as_deref()
                    .map(|id| names.move_anchor(&selection, id))
                    .transpose()?;
                ApiRequest::Window(WindowRequest::Move { selection, before })
            }
            Self::Balance { id } => ApiRequest::Window(WindowRequest::Resize {
                id: names.window(&id)?,
                resize: SplitResize::Balance,
            }),
            Self::Resize { id, block, amount } => ApiRequest::Window(WindowRequest::Resize {
                id: names.window(&id)?,
                resize: SplitResize::Pane {
                    pane: names.terminal(&block)?,
                    amount,
                },
            }),
            Self::ResizeDivider {
                id,
                first,
                second,
                percent,
            } => ApiRequest::Window(WindowRequest::Resize {
                id: names.window(&id)?,
                resize: SplitResize::Divider {
                    first: names.terminal(&first)?,
                    second: names.terminal(&second)?,
                    ratio: percent,
                },
            }),
        };
        stream::request(destination, &command)
    }
}

#[derive(clap::Args)]
pub(crate) struct NewWindow {
    #[command(flatten)]
    session: launch::Session,
    #[command(flatten)]
    shell: launch::Shell,
    #[command(flatten)]
    layout: launch::LayoutLaunch,
    /// Name the new window.
    #[arg(long, requires = "layout")]
    name: Option<String>,
    /// Use this window ID for the layout.
    #[arg(long, requires = "layout")]
    id: Option<WindowId>,
}

impl NewWindow {
    fn run(self, destination: &Destination) -> Result<()> {
        let Some((request_id, layout)) = self.layout.resolve(destination)? else {
            return self.shell.new_window(destination, self.session);
        };
        let mut targets = Targets::new(destination);
        let block = destination.current_block()?;
        let session = self.session.resolve(&mut targets, block)?;
        let inherit_from = block.map(|block| targets.process(block)).transpose()?;
        let request = ApiRequest::Window(WindowRequest::Build {
            request_id,
            session,
            inherit_from,
            window: InitialWindow::Layout {
                id: self.id,
                name: self.name,
                layout,
            },
        });
        let receipt = destination.request(&request)?.built_window()?;
        super::print_api(&receipt)
    }
}

fn divider_percent(value: &str) -> Result<SplitRatio, &'static str> {
    let percent = value.parse().map_err(|_| "Expected a whole percentage")?;
    SplitRatio::from_percent(percent)
}

#[derive(clap::Args)]
pub(crate) struct Placement {
    /// Destination window in the block's session.
    to: String,
    direction: MoveDirection,
    /// Split this block. The default is the first other block in the destination.
    #[arg(long, visible_alias = "after", value_name = "BLOCK")]
    anchor: Option<String>,
    /// Split beside the smallest group that contains the anchor and this block.
    #[arg(long, value_name = "BLOCK", requires = "anchor")]
    group_with: Option<String>,
    /// Give the moved block 1 to 99 percent of the split. Omit to use the host split policy.
    #[arg(long, visible_alias = "ratio")]
    percent: Option<PanePercent>,
    /// Reuse this ID when retrying the same move after a lost reply.
    #[arg(long)]
    request_id: Option<RequestId>,
}

impl Placement {
    fn resolve(
        self,
        names: &mut Targets<'_>,
        pane: ProcessRef,
        from: MoveSource,
        focus: MoveFocus,
    ) -> Result<ApiRequest> {
        let anchor = match self.anchor {
            Some(id) => {
                let first = names.terminal(&id)?;
                Some(names.split_anchor(first, self.group_with.as_deref())?)
            }
            None => None,
        };
        let destination = self
            .direction
            .split(names.window(&self.to)?, anchor, self.percent);
        Ok(ApiRequest::Block(BlockRequest::Move {
            request_id: self.request_id.unwrap_or_else(request_id),
            pane,
            from,
            focus,
            to: MoveDestination::Split(destination),
        }))
    }
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum MoveDirection {
    Right,
    Left,
    Up,
    Down,
}

impl MoveDirection {
    fn split(
        self,
        id: WindowId,
        anchor: Option<SplitAnchor<ProcessRef>>,
        percent: Option<PanePercent>,
    ) -> MoveSplit {
        let (axis, side) = match self {
            Self::Left => (SplitAxis::Horizontal, SplitSide::Before),
            Self::Right => (SplitAxis::Horizontal, SplitSide::After),
            Self::Up => (SplitAxis::Vertical, SplitSide::Before),
            Self::Down => (SplitAxis::Vertical, SplitSide::After),
        };
        let mut split = MoveSplit {
            id,
            anchor,
            axis,
            side,
            ratio: None,
        };
        split.ratio = percent.map(|percent| percent.first_child(split.placement()));
        split
    }
}

#[derive(Subcommand)]
pub(crate) enum Block {
    #[command(flatten)]
    Methods(super::blocks::Operations),
    /// Start a detached terminal or service.
    New {
        session: Option<String>,
        #[command(flatten)]
        provider: super::blocks::Provider,
    },
    /// Select a placed block and activate its window in the session.
    Focus {
        block: String,
        window: Option<String>,
        /// Show only this block. Omit this flag to show the full layout.
        #[arg(long)]
        zoom: bool,
    },
    /// Remove a block from a window and leave it running.
    Detach { block: String, window: String },
    /// Place a detached block in a window.
    Place {
        block: String,
        #[command(flatten)]
        placement: Placement,
    },
    /// Close panes in one window with Undo, or stop one detached block immediately.
    Close {
        block: String,
        #[arg(value_name = "BLOCK")]
        others: Vec<String>,
    },
    /// Move a live block beside another block in this window or another window in the session.
    Move {
        block: String,
        from: String,
        /// Keep the destination tab's selection when moving between tabs.
        #[arg(long)]
        keep_focus: bool,
        #[command(flatten)]
        placement: Placement,
    },
    /// List listening ports.
    Ports { block: String },
    /// Set a label. Pass an empty string to clear it.
    Rename { block: String, label: String },
    /// Exchange two blocks in the same session.
    #[command(
        override_usage = "kade block swap FIRST SECOND\n       kade block swap WINDOW FIRST SECOND"
    )]
    Swap {
        first: String,
        second: String,
        /// Third argument in the form that starts with a window.
        legacy_second: Option<String>,
    },
    /// Check or acquire control of a terminal.
    Control { block: String, operation: Control },
}

impl Block {
    pub(super) fn run(self, destination: &Destination) -> Result<()> {
        let mut names = Targets::new(destination);
        let command = match self {
            Self::Methods(command) => return command.run(destination),
            Self::New { session, provider } => {
                provider.create(session.map(|name| names.session(&name)).transpose()?)?
            }
            Self::Focus {
                block,
                window,
                zoom,
            } => {
                let block = names.block(&block)?;
                let window = match window {
                    Some(window) => names.window(&window)?,
                    None => names.placement(block)?,
                };
                ApiRequest::Block(BlockRequest::select(window, block, zoom))
            }
            Self::Detach { block, window } => ApiRequest::Block(BlockRequest::Detach {
                block: names.block(&block)?,
                from: names.window(&window)?,
            }),
            Self::Place { block, placement } => {
                let pane = names.terminal(&block)?;
                placement.resolve(&mut names, pane, MoveSource::Detached, MoveFocus::Keep)?
            }
            Self::Close { block, others } => return close_blocks(destination, &block, &others),
            Self::Move {
                block,
                from,
                keep_focus,
                placement,
            } => {
                let pane = names.terminal(&block)?;
                let source = match (placement.request_id, from.parse()) {
                    (Some(_), Ok(id)) => id,
                    _ => names.window(&from)?,
                };
                let focus = if keep_focus {
                    MoveFocus::Keep
                } else {
                    MoveFocus::Follow
                };
                placement.resolve(&mut names, pane, MoveSource::Window(source), focus)?
            }
            Self::Ports { block } => ApiRequest::Terminal(TerminalRequest::Ports {
                terminal: stream::terminal(destination, &block)?,
            }),
            Self::Rename { block, label } => ApiRequest::Block(BlockRequest::Rename {
                terminal: stream::terminal(destination, &block)?,
                label: (!label.is_empty()).then_some(label),
            }),
            Self::Swap {
                first,
                second,
                legacy_second,
            } => swap(&mut names, &first, &second, legacy_second.as_deref())?,
            Self::Control { block, operation } => match operation {
                Control::Status => ApiRequest::Terminal(TerminalRequest::Control {
                    terminal: stream::terminal(destination, &block)?,
                }),
                Control::Watch => {
                    return control::follow(
                        destination,
                        &stream::binding(destination, &block)?,
                        None,
                    );
                }
                Control::Request => {
                    return control::follow(
                        destination,
                        &stream::binding(destination, &block)?,
                        Some(Claim::Request),
                    );
                }
                Control::Take => {
                    return control::follow(
                        destination,
                        &stream::binding(destination, &block)?,
                        Some(Claim::Take),
                    );
                }
            },
        };
        stream::request(destination, &command)
    }
}

fn close_blocks(destination: &Destination, first: &str, others: &[String]) -> Result<()> {
    let mut names = Targets::new(destination);
    let block = names.block(first)?;
    let Some(source) = names.window_for(block)? else {
        ensure!(others.is_empty(), "Close a detached block on its own");
        return stream::request(
            destination,
            &ApiRequest::Block(BlockRequest::Close { block }),
        );
    };

    let mut terminals = vec![names.process(block)?];
    for reference in others {
        let id = names.block(reference)?;
        ensure!(
            names.window_for(id)? == Some(source),
            "Select panes from one window"
        );
        terminals.push(names.process(id)?);
    }
    let command = ApiRequest::Window(WindowRequest::CloseBlocks {
        client: None,
        source,
        terminals,
        close: close_id(),
        at: names.snapshot()?.catalog.version,
    });
    destination.request(&command)?.closed()?;
    Ok(())
}

fn swap(
    names: &mut Targets<'_>,
    first: &str,
    second: &str,
    legacy_second: Option<&str>,
) -> Result<ApiRequest> {
    let (window, first, second) = match legacy_second {
        Some(other) => (Some(names.window(first)?), second, other),
        None => (None, first, second),
    };
    let pane = names.terminal(first)?;
    let target = names.terminal(second)?;
    let destination = names.placement(target.block)?;
    if window == Some(destination) {
        return Ok(ApiRequest::Window(WindowRequest::Arrange {
            id: destination,
            pane,
            target,
            placement: PanePlacement::Swap,
        }));
    }

    let source = match window {
        Some(id) => id,
        None => names.placement(pane.block)?,
    };
    Ok(ApiRequest::Block(BlockRequest::Swap {
        request_id: request_id(),
        at: names.snapshot()?.catalog.version,
        first: PlacedPane {
            window: source,
            process: pane,
        },
        second: PlacedPane {
            window: destination,
            process: target,
        },
    }))
}

#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum Control {
    Status,
    Watch,
    Request,
    Take,
}
