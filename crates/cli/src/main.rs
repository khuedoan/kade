//! Run a Kade workspace or peer command.

mod accounts;
mod api;
mod cli;
mod copy;
mod forward;
mod peer;
mod publish;
mod tunnel;

use anyhow::Result;
use clap::{Arg, Command, CommandFactory as _, Parser, Subcommand};
use clap_complete::Shell;
use kade_protocol::ErrorCode;
use kade_protocol::api::request::RequestError;
use std::process::ExitCode;
use std::{env, io, process};
use tracing::{Level, subscriber};
use tracing_subscriber::filter::{Targets, filter_fn};
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt as _;

/// Run programs and manage Kade workspaces.
#[derive(Parser)]
#[command(name = "kade", version)]
#[command(
    after_help = "Run 'kade host' to start a workspace. Use 'kade peer --help' for remote access."
)]
struct Kade {
    /// Select a host, Unix socket, or `account:NAME@DIRECTORY_ADDRESS`. Defaults to `KADE_SERVER`.
    #[arg(short = 'S', long, global = true, value_name = "SERVER")]
    server: Option<cli::Selector>,
    #[command(subcommand)]
    command: Operation,
}

#[derive(Subcommand)]
enum Operation {
    #[command(flatten)]
    Workspace(cli::Command),
    /// Discover and call the workspace API.
    #[command(subcommand)]
    Api(api::WorkspaceApi),
    /// Copy files between local and remote machines.
    Cp(copy::Copy),
    /// Forward TCP ports or Unix sockets through a host.
    #[command(subcommand, visible_alias = "fwd")]
    Forward(forward::Command),
    /// Pair devices and forward connections.
    #[command(subcommand)]
    #[command(after_help = "Run 'kade peer serve --help' for access and network options.")]
    Peer(peer::Peer),
    /// Publish an authorized directory of account routes.
    LoginServer(accounts::Serve),
    /// Print a shell completion script.
    Completions { shell: Shell },
}

fn main() -> Result<ExitCode> {
    let result = run();
    if let Err(error) = &result
        && let Some(target) = error.downcast_ref::<cli::TargetError>()
    {
        eprintln!("Error: {target}");
        process::exit(cli::TargetError::EXIT_STATUS);
    }
    if let Err(error) = &result
        && let Some(request) = error.downcast_ref::<RequestError>()
        && request.code() == ErrorCode::UnknownOperation
    {
        eprintln!("Error: {request}");
        process::exit(3);
    }
    result
}

fn run() -> Result<ExitCode> {
    let targets = env::var("RUST_LOG")
        .ok()
        .and_then(|value| value.parse::<Targets>().ok())
        .unwrap_or_else(|| Targets::new().with_default(Level::WARN));
    let output = fmt::layer()
        .compact()
        .with_ansi(false)
        .with_writer(io::stderr);
    subscriber::set_global_default(
        tracing_subscriber::registry()
            .with(filter_fn(|metadata| metadata.target().starts_with("kade")))
            .with(targets)
            .with(output),
    )?;
    let args = env::args_os();
    if args.len() == 1 {
        Kade::command().print_help()?;
        return Ok(ExitCode::SUCCESS);
    }
    #[cfg(target_os = "linux")]
    let args = {
        let mut args = args.collect();
        cli::translate_legacy_install_args(&mut args);
        args
    };
    let command = match Kade::try_parse_from(args) {
        Ok(command) => command,
        Err(error) => {
            error.print()?;
            process::exit(i32::from(error.use_stderr()));
        }
    };
    let Kade { server, command } = command;
    match command {
        Operation::Workspace(command) => command.run(server),
        Operation::Api(action) => action.run(server),
        Operation::Peer(command) => {
            cli::require_local(server.as_ref(), "peer")?;
            peer::run(command)
        }
        Operation::LoginServer(options) => {
            cli::require_local(server.as_ref(), "login-server")?;
            options.run()
        }
        Operation::Forward(command) => command.run(server),
        Operation::Cp(command) => return command.run(server),
        Operation::Completions { shell } => {
            cli::require_local(server.as_ref(), "completions")?;
            let mut command = public_commands(Kade::command());
            clap_complete::generate(shell, &mut command, "kade", &mut io::stdout().lock());
            Ok(())
        }
    }
    .map(|()| ExitCode::SUCCESS)
}

fn public_commands(command: Command) -> Command {
    let command = command.mut_subcommands(public_commands);
    if !command.get_subcommands().any(Command::is_hide_set)
        && !command.get_arguments().any(Arg::is_hide_set)
    {
        return command;
    }
    let mut public = Command::new(command.get_name().to_owned())
        .about(command.get_about().cloned().unwrap_or_default())
        .args(
            command
                .get_arguments()
                .filter(|arg| !arg.is_hide_set())
                .cloned(),
        )
        .subcommands(
            command
                .get_subcommands()
                .filter(|sub| !sub.is_hide_set())
                .cloned(),
        );
    if let Some(version) = command.get_version() {
        public = public.version(version.to_owned());
    }
    public
}

#[test]
fn command_definitions_are_consistent() {
    Kade::command().debug_assert();
    let public = public_commands(Kade::command());
    assert!(
        public
            .find_subcommand("peer")
            .unwrap()
            .find_subcommand("publisher")
            .is_none()
    );
    public.debug_assert();
}

fn stop_signal() -> io::Result<impl Future<Output = ()>> {
    let signal = exit_signal()?;
    Ok(async move {
        let _status = signal.await;
    })
}

fn exit_signal() -> io::Result<impl Future<Output = ExitCode>> {
    use tokio::signal::unix::{self, SignalKind};

    let mut interrupt = unix::signal(SignalKind::interrupt())?;
    let mut terminate = unix::signal(SignalKind::terminate())?;

    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => ExitCode::from(130),
            _ = terminate.recv() => ExitCode::from(143),
        }
    })
}
