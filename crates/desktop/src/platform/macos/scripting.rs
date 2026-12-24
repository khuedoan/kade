//! Dispatch native Apple events on GPUI's main thread.

mod project;
mod request;
#[cfg(test)]
mod tests;

use self::project::{Launch, Project};
use self::request::{Change, FolderArgument, Request};
use super::front_window;
use crate::actions::control;
use crate::hosts::{HostDeck, activate};
use crate::settings;
use crate::window::Desktop;
use anyhow::{Context as _, Result, ensure};
use async_channel::Receiver;
use gpui::{App, AppContext as _, AsyncApp, Context, Window};
use kade_client::session::structure::LaunchDirectory;
use kade_config::commands::Builtin;
use kade_protocol::api::client::ClientAction;
use kade_protocol::api::session::SessionView;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{ClassType as _, MainThreadOnly, Message as _, define_class};
use objc2_foundation::{NSArray, NSDictionary, NSScriptCommand, NSString, ns_string};
use std::cell::OnceCell;

thread_local! {
    static APP: OnceCell<AsyncApp> = const { OnceCell::new() };
}

define_class!(
    // SAFETY: Cocoa Scripting owns construction and dispatches Apple events on the main thread.
    #[unsafe(super(NSScriptCommand))]
    #[thread_kind = MainThreadOnly]
    #[name = "KadeScriptCommand"]
    struct ScriptCommand;

    impl ScriptCommand {
        // SAFETY: The signature matches NSScriptCommand.performDefaultImplementation.
        #[unsafe(method_id(performDefaultImplementation))]
        fn perform(&self) -> Option<Retained<AnyObject>> {
            APP.with(|app| {
                let cx = app.get()?;
                let request = Request::decode(
                    self.commandDescription().appleEventCode(),
                    self.directParameter(),
                    self.evaluatedArguments().as_deref(),
                );
                match request.and_then(|request| cx.update(|cx| request.run(cx))) {
                    Ok(Reply::Ready(value)) => value,
                    Err(error) => {
                        self.fail(&error.to_string());
                        None
                    }
                    Ok(Reply::Session(reply, _)) => {
                        self.suspendExecution();
                        let command = self.retain();
                        cx.spawn(async move |_| {
                            let result = session_reply(reply)
                                .await
                                .map(|session| Some(item(session.id.to_string(), &session.name)));
                            command.finish(result);
                        }).detach();
                        None
                    }
                }
            })
        }
    }
);

pub(super) fn install(cx: &App) {
    ScriptCommand::class();
    APP.with(|app| {
        app.set(cx.to_async())
            .unwrap_or_else(|_| unreachable!("one application"));
    });
}

type Value = Retained<AnyObject>;

enum Reply {
    Ready(Option<Value>),
    Session(Receiver<Result<SessionView, String>>, Machine),
}

async fn session_reply(reply: Receiver<Result<SessionView, String>>) -> Result<SessionView> {
    reply
        .recv()
        .await
        .context("Session request cancelled")?
        .map_err(anyhow::Error::msg)
}

fn item(id: impl AsRef<str>, name: &str) -> Value {
    NSDictionary::<NSString, NSString>::from_retained_objects(
        &[ns_string!("identifier"), ns_string!("name")],
        &[NSString::from_str(id.as_ref()), NSString::from_str(name)],
    )
    .into_super()
    .into_super()
}

fn list(items: impl Iterator<Item = Value>) -> Reply {
    let items: Vec<_> = items.collect();
    Reply::Ready(Some(
        NSArray::from_retained_slice(&items)
            .into_super()
            .into_super(),
    ))
}

impl ScriptCommand {
    fn fail(&self, message: &str) {
        self.setScriptErrorNumber(-10000);
        self.setScriptErrorString(Some(&NSString::from_str(message)));
    }

    fn finish(&self, result: Result<Option<Value>>) {
        let value = result.unwrap_or_else(|error| {
            self.fail(&error.to_string());
            None
        });
        #[expect(
            unsafe_code,
            reason = "Cocoa Scripting accepts an untyped Apple event result"
        )]
        // SAFETY: Each request resumes once with the record, array or nil declared in Kade.sdef.
        unsafe {
            self.resumeExecutionWithResult(value.as_deref());
        }
    }
}

impl Request {
    fn run(self, cx: &mut App) -> Result<Reply> {
        match self {
            Self::ListActions => Ok(list(Builtin::ALL.iter().filter_map(|action| {
                control::allowed_command(action.invocation())
                    .map(|_| item(action.invocation(), action.label()))
            }))),
            Self::ListMachines => with_deck(cx, |deck, _, cx| {
                Ok(list(
                    deck.machines(cx).map(|view| machine_item(view.read(cx))),
                ))
            }),
            Self::CurrentMachine => with_machine(cx, Target::Active, |app, _, _| {
                Ok(Reply::Ready(Some(machine_item(app))))
            }),
            Self::CurrentSession => with_machine(cx, Target::Active, |app, _, _| {
                Ok(Reply::Ready(app.workspace.current_session().and_then(
                    |id| {
                        app.workspace
                            .catalog()
                            .session_name(id)
                            .map(|name| item(id.to_string(), name))
                    },
                )))
            }),
            Self::ListSessions(machine) => {
                with_machine(cx, Target::Query(machine.as_deref()), |app, _, _| {
                    let sessions = app
                        .workspace
                        .catalog()
                        .live_sessions()
                        .context("Machine unavailable")?;
                    Ok(list(sessions.iter().map(|session| {
                        item(session.id.to_string(), &session.name)
                    })))
                })
            }
            Self::PerformAction(name) => with_machine(cx, Target::Active, |app, w, cx| {
                app.client_request(ClientAction::Do { name }, w, cx)?;
                Ok(Reply::Ready(None))
            }),
            Self::Change { machine, command } => {
                let machine = machine.as_deref();
                with_machine(cx, Target::Control(machine), |app, w, cx| {
                    command.run(app, w, cx, machine)
                })
            }
        }
    }
}

fn machine_item(app: &Desktop) -> Value {
    item(
        app.workspace.host().identity(),
        &app.workspace.host_display_name(),
    )
}

struct Machine {
    id: String,
    name: String,
}

impl Machine {
    fn from_desktop(app: &Desktop) -> Self {
        Self {
            id: app.workspace.host().identity().into(),
            name: app.workspace.host_display_name(),
        }
    }

    fn session_item(&self, id: impl AsRef<str>, name: &str) -> Value {
        NSDictionary::<NSString, NSString>::from_retained_objects(
            &[
                ns_string!("identifier"),
                ns_string!("name"),
                ns_string!("machine"),
                ns_string!("machineName"),
            ],
            &[
                NSString::from_str(id.as_ref()),
                NSString::from_str(name),
                NSString::from_str(&self.id),
                NSString::from_str(&self.name),
            ],
        )
        .into_super()
        .into_super()
    }
}

pub(super) struct ShortcutScript(ShortcutRequest);

enum ShortcutRequest {
    Sessions { only_current: bool },
    Command(Request),
}

impl ShortcutScript {
    pub(super) fn decode(
        code: u32,
        direct: Option<Value>,
        args: Option<&NSDictionary<NSString, AnyObject>>,
    ) -> Result<Self> {
        let request = match &code.to_be_bytes() {
            b"CurS" => ShortcutRequest::Sessions { only_current: true },
            b"Sess" => ShortcutRequest::Sessions {
                only_current: false,
            },
            b"Acts" | b"Mach" | b"Perf" | b"Show" | b"NewS" | b"RunC" => {
                ShortcutRequest::Command(Request::decode(code, direct, args)?)
            }
            _ => anyhow::bail!("Unsupported Kade Shortcut"),
        };
        Ok(Self(request))
    }

    #[expect(
        clippy::future_not_send,
        reason = "A Shortcut reads the active GPUI deck and returns its AppKit value on the main thread"
    )]
    pub(super) async fn run(self, cx: &AsyncApp) -> Result<Option<Value>> {
        let reply = cx.update(|cx| match self.0 {
            ShortcutRequest::Command(command) => command.run(cx),
            ShortcutRequest::Sessions { only_current } => with_deck(cx, |deck, _, cx| {
                if only_current {
                    let desktop = deck.active(cx);
                    let app = desktop.read(cx);
                    let machine = Machine::from_desktop(app);
                    let session = app.workspace.current_session().and_then(|id| {
                        app.workspace
                            .catalog()
                            .session_name(id)
                            .map(|name| machine.session_item(id.to_string(), name))
                    });
                    Ok(list(session.into_iter()))
                } else {
                    Ok(list(deck.machines(cx).flat_map(|desktop| {
                        let app = desktop.read(cx);
                        let machine = Machine::from_desktop(app);
                        app.workspace
                            .catalog()
                            .live_sessions()
                            .into_iter()
                            .flatten()
                            .map(move |session| {
                                machine.session_item(session.id.to_string(), &session.name)
                            })
                    })))
                }
            }),
        })?;

        match reply {
            Reply::Ready(value) => Ok(value),
            Reply::Session(reply, machine) => {
                let session = session_reply(reply).await?;
                Ok(Some(
                    machine.session_item(session.id.to_string(), &session.name),
                ))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Target<'a> {
    Active,
    Query(Option<&'a str>),
    Control(Option<&'a str>),
}

fn with_deck(
    cx: &mut App,
    operation: impl FnOnce(&mut HostDeck, &mut Window, &mut Context<HostDeck>) -> Result<Reply>,
) -> Result<Reply> {
    let window = front_window(cx).context("No open Kade window")?;
    window.update(cx, operation)?
}

fn with_machine(
    cx: &mut App,
    target: Target<'_>,
    operation: impl FnOnce(&mut Desktop, &Window, &mut Context<Desktop>) -> Result<Reply>,
) -> Result<Reply> {
    with_deck(cx, |deck, w, cx| {
        let machine = match target {
            Target::Active => None,
            Target::Query(machine) => machine,
            Target::Control(machine) => {
                if machine.is_some() {
                    let active = deck.active(cx);
                    let active = active.read(cx);
                    active.input.check_control(&active.overlay)?;
                }
                machine
            }
        };
        let view = if let Some(id) = machine {
            select_machine(
                deck.machines(cx)
                    .map(|view| (view.read(cx).workspace.host().identity(), view)),
                id,
            )?
            .clone()
        } else {
            deck.active(cx)
        };
        view.update(cx, |app, cx| operation(app, w, cx))
    })
}

impl Change {
    fn run(
        self,
        app: &mut Desktop,
        w: &Window,
        cx: &mut Context<Desktop>,
        machine: Option<&str>,
    ) -> Result<Reply> {
        app.input.check_control(&app.overlay)?;
        let local = !app.workspace.host().is_remote();
        let (reply, activate_view) = match self {
            Self::ShowSession(reference) => {
                let sessions = app
                    .workspace
                    .catalog()
                    .live_sessions()
                    .context("Machine unavailable")?;
                let id = SessionView::resolve(sessions, &reference)?;
                app.browse_session(id, cx);
                (Reply::Ready(None), true)
            }
            Self::NewSession {
                name,
                folder,
                command,
            } => (new_session(app, cx, machine, name, folder, command)?, local),
            Self::RunCommand {
                session,
                folder,
                command,
            } => (
                run_command(app, cx, machine, session, folder, command)?,
                local,
            ),
        };
        if activate_view {
            cx.activate(true);
            activate(app, w, cx);
        }
        Ok(reply)
    }
}

fn new_session(
    app: &mut Desktop,
    cx: &Context<Desktop>,
    machine: Option<&str>,
    name: Option<String>,
    folder: Option<FolderArgument>,
    command: Option<String>,
) -> Result<Reply> {
    let host = app.workspace.host();
    let folder = folder.map(|folder| folder.into_path(host)).transpose()?;
    let program = command.map(project::program).transpose()?;
    if host.is_remote() || folder.is_some() || program.is_some() {
        ensure!(
            app.workspace.catalog().pending_session().is_none(),
            "A session change is in progress"
        );
        return start_project(
            app,
            Project::New {
                name,
                folder,
                program,
            },
            cx,
            machine,
        );
    }

    ensure!(
        app.workspace.can_add_tab(),
        "Cannot add a tab on this machine"
    );
    let (send, receive) = async_channel::bounded(1);
    app.workspace
        .create_session(&mut app.input, name, Some(send))?;
    Ok(Reply::Session(receive, Machine::from_desktop(app)))
}

fn run_command(
    app: &Desktop,
    cx: &Context<Desktop>,
    machine: Option<&str>,
    session: Option<String>,
    folder: Option<FolderArgument>,
    command: String,
) -> Result<Reply> {
    let workspace = &app.workspace;
    let sessions = workspace
        .catalog()
        .live_sessions()
        .context("Machine unavailable")?;
    let current = workspace.current_session();
    let session = match session {
        Some(reference) => SessionView::resolve(sessions, &reference)?,
        None => current.context("Select a session or use in session")?,
    };
    let session = sessions
        .iter()
        .find(|entry| entry.id == session)
        .context("Unknown session")?;
    let directory = folder
        .map(|folder| folder.into_path(workspace.host()))
        .transpose()?
        .map_or_else(
            || {
                workspace
                    .focused_pane()
                    .filter(|_| current == Some(session.id))
                    .and_then(|pane| workspace.panes()[&pane].process)
                    .map_or(LaunchDirectory::Default, LaunchDirectory::Inherit)
            },
            LaunchDirectory::Path,
        );
    let program = project::program(command)?;
    start_project(
        app,
        Project::Run {
            session: session.clone(),
            directory,
            program,
        },
        cx,
        machine,
    )
}

fn select_machine<'a, T>(machines: impl Iterator<Item = (&'a str, T)>, id: &str) -> Result<T> {
    let mut matches =
        machines.filter_map(|(identity, machine)| (identity == id).then_some(machine));
    let machine = matches
        .next()
        .context("Unknown machine. Use an ID from list machines")?;
    ensure!(matches.next().is_none(), "Machine ID is ambiguous");
    Ok(machine)
}

fn start_project(
    app: &Desktop,
    project: Project,
    cx: &Context<Desktop>,
    machine: Option<&str>,
) -> Result<Reply> {
    let config = settings::script_launch(cx)?;
    ensure!(
        app.workspace.can_add_tab(),
        "Cannot add a tab on this machine"
    );
    let epoch = app
        .workspace
        .catalog()
        .live_epoch()
        .context("Machine unavailable")?;
    let launch = Launch::try_new(app.workspace.host(), epoch, project, machine, config)?;
    let (send, receive) = async_channel::bounded(1);
    cx.background_spawn(async move {
        let result = launch.execute().map_err(|error| error.to_string());
        drop(send.try_send(result));
    })
    .detach();
    Ok(Reply::Session(receive, Machine::from_desktop(app)))
}
