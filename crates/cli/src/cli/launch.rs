//! Resolve shell and job destinations before asking the host for a process.

use super::targets::Targets;
use super::{Destination, print_api, stream};
use anyhow::{Context as _, Result, ensure};
use clap::{ArgAction, Args, ValueEnum};
use kade_client::api;
use kade_client::api::request_id;
use kade_protocol::api::block::{LaunchOptions, PaneSplit, PaneTarget, Program};
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::api::request::{ApiRequest, ServerRequest, TerminalRequest, WindowRequest};
use kade_protocol::api::server::WaitTarget;
use kade_protocol::api::session::{InitialLayout, SessionScope};
use kade_protocol::api::window::{PanePercent, SplitDirection};
use kade_protocol::{BlockId, RequestId};
use std::{env, path};
use uuid::Uuid;

#[derive(Args)]
struct Launch {
    /// Start in this directory.
    #[arg(long, short = 'c', value_name = "DIR", value_parser = clap::builder::NonEmptyStringValueParser::new())]
    cwd: Option<String>,
    /// Return the exit status of the new process.
    #[arg(long)]
    wait: bool,
    #[command(flatten)]
    options: BlockOptions,
}

#[derive(Args)]
struct BlockOptions {
    /// Set a variable or copy it from this environment. Repeat as needed.
    #[arg(long, value_name = "KEY[=VALUE]", value_parser = variable)]
    env: Vec<(String, String)>,
    /// Set the initial block label.
    #[arg(long)]
    label: Option<String>,
    /// Focus a new window or split by default. Use --focus=false to keep the selection.
    #[arg(
        long, action = ArgAction::Set, num_args = 0..=1, require_equals = true,
        default_missing_value = "true"
    )]
    focus: Option<bool>,
    /// Keep the final screen until you press Enter.
    #[arg(long)]
    keep_open: bool,
}

pub(super) fn directory(destination: &Destination, path: &str) -> Result<String> {
    if !destination.uses_local_context() {
        return Ok(path.to_owned());
    }
    ensure!(!path.is_empty(), "Missing working directory");
    path::absolute(path)?
        .into_os_string()
        .into_string()
        .ok()
        .context("Working directory must be UTF-8")
}

pub(super) fn initial_directories(
    destination: &Destination,
    layout: &mut InitialLayout,
) -> Result<()> {
    match layout {
        InitialLayout::Pane(pane) => initial_directory(destination, &mut pane.cwd),
        InitialLayout::Split { first, second, .. } => {
            initial_directories(destination, first)?;
            initial_directories(destination, second)
        }
    }
}

pub(super) fn initial_directory(destination: &Destination, cwd: &mut Option<String>) -> Result<()> {
    if let Some(cwd) = cwd {
        *cwd = directory(destination, cwd)?;
    }
    Ok(())
}

#[derive(Args)]
pub(super) struct LayoutLaunch {
    /// Start all panes in this JSON layout together.
    #[arg(long, value_name = "JSON", value_parser = initial_layout,
        conflicts_with_all = ["cwd", "wait", "env", "label", "focus", "keep_open", "argv"])]
    layout: Option<Box<InitialLayout>>,
    /// Reuse this key and all layout arguments after a lost reply.
    #[arg(long, requires = "layout")]
    request_id: Option<RequestId>,
}

impl LayoutLaunch {
    pub(super) fn resolve(
        self,
        destination: &Destination,
    ) -> Result<Option<(RequestId, InitialLayout)>> {
        let Some(mut layout) = self.layout else {
            return Ok(None);
        };
        initial_directories(destination, &mut layout)?;
        Ok(Some((self.request_id.unwrap_or_else(request_id), *layout)))
    }
}

fn initial_layout(value: &str) -> Result<Box<InitialLayout>, serde_json::Error> {
    serde_json::from_str(value)
}

fn variable(arg: &str) -> Result<(String, String)> {
    if let Some((key, val)) = arg.split_once('=') {
        return Ok((key.to_owned(), val.to_owned()));
    }
    Ok((
        arg.to_owned(),
        env::var(arg).with_context(|| format!("Cannot read environment variable {arg}"))?,
    ))
}

#[derive(Args)]
pub(crate) struct Shell {
    #[command(flatten)]
    launch: Launch,
    /// Use this command instead of the default shell.
    #[arg(last = true, value_name = "COMMAND", num_args = 1..)]
    argv: Vec<String>,
}

#[derive(Args)]
pub(crate) struct Session {
    /// Open a window in this session.
    #[arg(long, conflicts_with = "no_session")]
    session: Option<String>,
    /// Open a window outside any named session.
    #[arg(long)]
    no_session: bool,
}

impl Shell {
    pub(super) fn new_window(self, destination: &Destination, session: Session) -> Result<()> {
        let target = session.target(destination)?;
        self.open(destination, target)
    }

    fn open(self, destination: &Destination, target: PaneTarget) -> Result<()> {
        let argv = (!self.argv.is_empty())
            .then(|| Program::try_from(self.argv))
            .transpose()?;
        self.launch.place(destination, target, argv, Output::Window)
    }
}

impl Session {
    fn target(self, destination: &Destination) -> Result<PaneTarget> {
        let block = destination.current_block()?;
        let mut targets = Targets::new(destination);
        let scope = self.resolve(&mut targets, block)?;
        Ok(PaneTarget::NewWindow {
            id: api::window_id(),
            session: scope.id(),
            inherit_from: block.map(|block| targets.process(block)).transpose()?,
        })
    }

    pub(super) fn resolve(
        self,
        targets: &mut Targets<'_>,
        block: Option<BlockId>,
    ) -> Result<SessionScope> {
        let session = match (self.session, block) {
            (None, Some(source)) if !self.no_session => targets.resource(source)?.session,
            (Some(name), _) => Some(targets.session(&name)?),
            (None, _) => None,
        };
        Ok(session.into())
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum Direction {
    Right,
    Left,
    Up,
    Down,
    BestFit,
}

impl From<Direction> for SplitDirection {
    fn from(direction: Direction) -> Self {
        match direction {
            Direction::Right => Self::Right,
            Direction::Left => Self::Left,
            Direction::Up => Self::Up,
            Direction::Down => Self::Down,
            Direction::BestFit => Self::BestFit,
        }
    }
}

#[derive(Args)]
#[group(id = "split_options")]
struct SplitOptions {
    /// Split this block. The default is the current block.
    #[arg(long, value_name = "ANCHOR")]
    block: Option<String>,
    /// Split beside the smallest group that contains the anchor and this block.
    #[arg(long, value_name = "BLOCK")]
    group_with: Option<String>,
    /// Give the new block 1 to 99 percent of the space. Omit to use the host split policy.
    #[arg(long)]
    percent: Option<PanePercent>,
}

impl SplitOptions {
    fn target(
        self,
        destination: &Destination,
        explicit: Option<(String, String)>,
        direction: Direction,
        pane: String,
    ) -> Result<PaneSplit> {
        let mut targets = Targets::new(destination);
        let (id, anchor) = if let Some((window, block)) = explicit {
            ensure!(self.block.is_none(), "Split anchor specified twice");
            (targets.window(&window)?, targets.terminal(&block)?)
        } else {
            let block = match self.block {
                Some(reference) => targets.block(&reference)?,
                None => destination
                    .current_block()?
                    .context("Specify a block when running outside Kade")?,
            };
            let process = targets.process(block)?;
            (targets.placement(block)?, process)
        };
        Ok(PaneSplit {
            id,
            pane,
            anchor: targets.split_anchor(anchor, self.group_with.as_deref())?,
            direction: direction.into(),
            percent: self.percent,
            bounds: None,
        })
    }
}

#[derive(Args)]
pub(crate) struct Split {
    /// Use [WINDOW ANCHOR] [DIRECTION]. Choose right (default), left, up, down or best-fit.
    #[arg(num_args = 0..=3)]
    target: Vec<String>,
    #[command(flatten)]
    options: SplitOptions,
    #[command(flatten)]
    shell: Shell,
    #[command(flatten)]
    layout: LayoutLaunch,
}

impl Split {
    pub(super) fn run(self, destination: &Destination) -> Result<()> {
        let mut args = self.target.into_iter();
        let anchor = if args.len() >= 2 {
            args.next().zip(args.next())
        } else {
            None
        };
        let direction = args
            .next()
            .map(|dir| Direction::from_str(&dir, false))
            .transpose()
            .map_err(anyhow::Error::msg)?
            .unwrap_or(Direction::Right);
        if let Some((request_id, layout)) = self.layout.resolve(destination)? {
            let pane = format!("shell-{request_id}");
            let target = self.options.target(destination, anchor, direction, pane)?;
            let request = ApiRequest::Window(WindowRequest::Split {
                request_id,
                target,
                layout,
            });
            return print_api(&destination.request(&request)?.built_window()?);
        }
        let pane = format!("shell-{}", Uuid::new_v4().simple());
        let target = self.options.target(destination, anchor, direction, pane)?;
        self.shell.open(destination, PaneTarget::Split(target))
    }
}

#[derive(Args)]
#[command(mut_group("split_options", |group| group.requires("split")))]
pub(crate) struct Run {
    #[command(flatten)]
    launch: Launch,
    #[command(flatten)]
    session: Session,
    /// Run in a split instead of a detached block.
    #[arg(long, conflicts_with_all = ["session", "no_session"])]
    split: Option<Direction>,
    #[command(flatten)]
    options: SplitOptions,
    /// Run this command and pass all remaining arguments to it.
    #[arg(trailing_var_arg = true, required = true, num_args = 1.., value_name = "COMMAND")]
    argv: Vec<String>,
}

impl Run {
    pub(super) fn start(self, destination: &Destination) -> Result<()> {
        let program = Program::try_from(self.argv)?;
        let target = if let Some(direction) = self.split {
            let pane = format!("shell-{}", Uuid::new_v4().simple());
            PaneTarget::Split(self.options.target(destination, None, direction, pane)?)
        } else if self.session.session.is_some() || self.session.no_session {
            self.session.target(destination)?
        } else {
            let cwd = match self.launch.cwd {
                Some(path) => Some(directory(destination, &path)?),
                None if destination.uses_local_context() => Some(directory(destination, ".")?),
                None => None,
            };
            return stream::request(
                destination,
                &ApiRequest::Terminal(TerminalRequest::Run {
                    request_id: request_id(),
                    session: None,
                    argv: Some(program),
                    cwd,
                    wait: self.launch.wait,
                    options: self.launch.options.into(),
                }),
            );
        };
        self.launch
            .place(destination, target, Some(program), Output::Block)
    }
}

#[derive(Clone, Copy)]
enum Output {
    Block,
    Window,
}

impl From<BlockOptions> for LaunchOptions {
    fn from(options: BlockOptions) -> Self {
        Self {
            env: options.env.into_iter().collect(),
            label: options.label,
            focus: options.focus,
            keep_open: options.keep_open,
        }
    }
}

impl Launch {
    fn place(
        mut self,
        destination: &Destination,
        target: PaneTarget,
        argv: Option<Program>,
        output: Output,
    ) -> Result<()> {
        if matches!(target, PaneTarget::Split(_)) {
            self.options.focus.get_or_insert(true);
        }
        let command = ApiRequest::Window(WindowRequest::Launch {
            request_id: request_id(),
            target,
            cwd: self
                .cwd
                .as_deref()
                .map(|path| directory(destination, path))
                .transpose()?,
            argv,
            options: self.options.into(),
        });
        let result: PlacementReceipt = destination.query(&command)?.one()?;
        result.validate()?;
        match output {
            Output::Block => println!("{}", result.terminal.name),
            Output::Window => print_api(&result.destination)?,
        }
        if self.wait {
            stream::request(
                destination,
                &ApiRequest::Server(ServerRequest::Wait {
                    target: WaitTarget::Terminal {
                        terminal: result.terminal.process,
                    },
                    timeout_ms: None,
                }),
            )?;
        }
        Ok(())
    }
}
