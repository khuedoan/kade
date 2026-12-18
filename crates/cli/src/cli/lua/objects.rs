use super::super::launch;
use super::Destination;
use anyhow::Result;
use kade_client::Error as ClientError;
use kade_client::api::{self, request_id};
use kade_protocol::api::block::{
    BlockEvent, CaptureFormat, CaptureRange, LaunchOptions, PaneTarget, Program, TerminalBinding,
};
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::api::request::{
    ApiRequest, BlockRequest, ServerRequest, SessionRequest, TerminalRequest, WindowRequest,
};
use kade_protocol::api::server::WaitTarget;
use kade_protocol::api::session::SessionView;
use kade_protocol::api::window::{
    MAX_PANES_PER_WINDOW, SplitAxis, SplitRatio, TiledLayout, WindowLayout, WindowView,
};
use kade_protocol::{ErrorCode, ProcessRef, SessionId, WindowId};
use mlua::{Lua, LuaSerdeExt as _, Table, UserData, UserDataFields, UserDataMethods, Value};
use serde::Deserialize;

pub(super) fn install(lua: &Lua, kade: &Table) -> mlua::Result<()> {
    kade.set(
        "run",
        lua.create_function(|lua, options: Value| {
            lua.create_userdata(
                Job::start(&super::host(lua), lua.from_value(options)?, None)
                    .map_err(super::external)?,
            )
        })?,
    )?;

    kade.set(
        "block",
        lua.create_function(|lua, id: String| {
            let binding = resolve(&super::host(lua), id)?;
            lua.create_userdata(Block { binding })
        })?,
    )?;

    kade.set(
        "window",
        lua.create_function(|lua, reference: String| {
            let snapshot = super::host(lua).catalog().map_err(super::external)?.first;
            let id = api::target::window(&snapshot.windows, &reference).map_err(super::external)?;
            lua.create_userdata(Window { id })
        })?,
    )?;

    kade.set(
        "session",
        lua.create_function(|lua, name: String| {
            let id = find_session(&super::host(lua), &name).map_err(super::external)?;
            lua.create_userdata(Session { id })
        })?,
    )?;

    kade.set(
        "adopt_layout",
        lua.create_function(|lua, (name, root): (String, Value)| {
            let mut panes = Vec::new();
            let layout = layout(&super::host(lua), root, &mut panes, 0)?;

            let response = super::host(lua)
                .query(&ApiRequest::Window(WindowRequest::Create {
                    id: api::window_id(),
                    layout: WindowLayout {
                        name,
                        automatic_name: false,
                        blocks: panes,
                        tree: layout,
                        floating: Vec::new(),
                    },
                    before: None,
                }))
                .map_err(super::external)?;

            let window: WindowView = response.one().map_err(super::external)?;
            lua.create_userdata(Window { id: window.id })
        })?,
    )
}

#[derive(Clone)]
struct Block {
    binding: TerminalBinding,
}

impl Block {
    fn capture(&self, lua: &Lua) -> mlua::Result<mlua::LuaString> {
        let response = super::host(lua)
            .query(&ApiRequest::Terminal(TerminalRequest::Capture {
                terminal: self.binding.process,
                format: CaptureFormat::default(),
                range: CaptureRange::History,
            }))
            .map_err(super::external)?;

        lua.create_string(response.output)
    }
}

impl UserData for Block {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, block| Ok(block.binding.process.block.to_string()));
        fields.add_field_method_get("name", |_, block| Ok(block.binding.name.clone()));
        fields.add_field_method_get("process", |lua, block| lua.to_value(&block.binding.process));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("matches", |lua, block, address: Value| {
            Ok(lua.from_value::<ProcessRef>(address)? == block.binding.process)
        });
        methods.add_method("capture", |lua, block, ()| block.capture(lua));

        methods.add_method("send", |lua, block, text: String| {
            super::host(lua)
                .query(&ApiRequest::Block(BlockRequest::Event {
                    process: block.binding.process,
                    event: BlockEvent::Text(text),
                }))
                .map_err(super::external)?;
            Ok(())
        });
    }
}

fn snapshot(lua: &Lua, command: &ApiRequest) -> mlua::Result<Value> {
    let record: serde_json::Value = super::host(lua)
        .query(command)
        .map_err(super::external)?
        .one()
        .map_err(super::external)?;
    lua.to_value(&record)
}

struct Session {
    id: SessionId,
}

impl UserData for Session {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, session| Ok(session.id.to_string()));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("snapshot", |lua, session, ()| {
            snapshot(
                lua,
                &ApiRequest::Session(SessionRequest::Inspect { id: session.id }),
            )
        });
        methods.add_method("run", |lua, session, options: Value| {
            let options: RunOptions = lua.from_value(options)?;
            if options.session.is_some() {
                return Err(super::external("Specify the session only once"));
            }

            lua.create_userdata(
                Job::start(&super::host(lua), options, Some(session.id))
                    .map_err(super::external)?,
            )
        });
    }
}

#[derive(Clone)]
struct Window {
    id: WindowId,
}

impl UserData for Window {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("id", |_, window| Ok(window.id.to_string()));
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("snapshot", |lua, window, ()| {
            snapshot(
                lua,
                &ApiRequest::Window(WindowRequest::Inspect { id: window.id }),
            )
        });
    }
}

#[derive(Deserialize)]
struct RunOptions {
    argv: Program,
    cwd: Option<String>,
    session: Option<String>,
    #[serde(flatten)]
    launch: LaunchOptions,
}

struct Job {
    block: Block,
    window: Option<Window>,
}

impl Job {
    fn start(host: &Destination, options: RunOptions, owner: Option<SessionId>) -> Result<Self> {
        let RunOptions {
            argv,
            cwd,
            session,
            launch,
        } = options;

        let cwd = match cwd {
            Some(cwd) if host.uses_local_context() => Some(cwd),
            Some(cwd) => Some(launch::directory(host, &cwd)?),
            None if host.uses_local_context() => Some(launch::directory(host, ".")?),
            None => None,
        };

        let session = session
            .map(|name| find_session(host, &name))
            .transpose()?
            .or(owner);
        let (binding, window) = if let Some(session) = session {
            let result: PlacementReceipt = host
                .query(&ApiRequest::Window(WindowRequest::Launch {
                    request_id: request_id(),
                    target: PaneTarget::NewWindow {
                        inherit_from: None,
                        id: api::window_id(),
                        session: Some(session),
                    },
                    cwd,
                    argv: Some(argv),
                    options: launch,
                }))?
                .one()?;
            result.validate()?;
            (
                result.terminal,
                Some(Window {
                    id: result.destination.id,
                }),
            )
        } else {
            let response = host.query(&ApiRequest::Terminal(TerminalRequest::Run {
                request_id: request_id(),
                session: None,
                argv: Some(argv),
                cwd,
                wait: false,
                options: launch,
            }))?;

            (response.one()?, None)
        };

        Ok(Self {
            block: Block { binding },
            window,
        })
    }

    fn wait(&self, host: &Destination, timeout_ms: Option<u64>) -> Result<Option<i32>> {
        let command = ApiRequest::Server(ServerRequest::Wait {
            target: WaitTarget::Terminal {
                terminal: self.block.binding.process,
            },
            timeout_ms,
        });

        match host.query(&command) {
            Ok(response) => Ok(Some(response.code)),
            Err(error)
                if matches!(
                    error.downcast_ref::<ClientError>(),
                    Some(ClientError::Rejected(rejection)) if rejection.code == ErrorCode::WaitTimeout
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
}

impl UserData for Job {
    fn add_fields<F: UserDataFields<Self>>(fields: &mut F) {
        fields.add_field_method_get("block", |lua, job| lua.create_userdata(job.block.clone()));
        fields.add_field_method_get("window", |lua, job| {
            job.window
                .clone()
                .map(|window| lua.create_userdata(window))
                .transpose()
        });
    }

    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_method("status", |lua, job, ()| {
            let code = job
                .wait(&super::host(lua), Some(0))
                .map_err(super::external)?;
            let status = if code.is_some() { "exited" } else { "running" };
            Ok((status, code))
        });

        methods.add_method("wait", |lua, job, timeout_ms: Option<u64>| {
            let code = job
                .wait(&super::host(lua), timeout_ms)
                .map_err(super::external)?;
            Ok((code, code.is_none().then_some("timeout")))
        });

        methods.add_method("output", |lua, job, ()| job.block.capture(lua));
    }
}

fn find_session(host: &Destination, reference: &str) -> Result<SessionId> {
    let response = host.query(&ApiRequest::Session(SessionRequest::List {
        include_closed: false,
    }))?;
    let sessions: Vec<SessionView> =
        serde_json::from_value(serde_json::Value::Array(response.records))?;
    Ok(SessionView::resolve(&sessions, reference)?)
}

fn resolve(host: &Destination, name: String) -> mlua::Result<TerminalBinding> {
    host.query(&ApiRequest::Terminal(TerminalRequest::Resolve { name }))
        .map_err(super::external)?
        .one()
        .map_err(super::external)
}

pub(super) fn terminal_target(host: &Destination, value: Value) -> mlua::Result<ProcessRef> {
    match value {
        Value::String(id) => Ok(resolve(host, id.to_str()?.to_owned())?.process),
        Value::UserData(block) => Ok(block.borrow::<Block>()?.binding.process),
        _ => Err(super::external(
            "Expected a terminal selector or block handle",
        )),
    }
}

fn layout(
    host: &Destination,
    value: Value,
    panes: &mut Vec<ProcessRef>,
    depth: usize,
) -> mlua::Result<TiledLayout> {
    if depth >= 64 {
        return Err(super::external("The window split layout is too deep"));
    }

    if let Value::Table(split) = value {
        let axis = match split.raw_get::<String>("axis")?.as_str() {
            "x" => SplitAxis::Horizontal,
            "y" => SplitAxis::Vertical,
            _ => return Err(super::external("Expected a split axis of x or y")),
        };

        let ratio = split.raw_get::<Option<f64>>("ratio")?.unwrap_or(0.5);
        return Ok(TiledLayout::join(
            axis,
            SplitRatio::try_from(ratio).map_err(super::external)?,
            false,
            layout(host, split.raw_get("first")?, panes, depth + 1)?,
            layout(host, split.raw_get("second")?, panes, depth + 1)?,
        ));
    }

    let block = terminal_target(host, value)?;
    if panes.len() >= MAX_PANES_PER_WINDOW {
        return Err(super::external("The window layout has too many blocks"));
    }

    let index = u8::try_from(panes.len()).map_err(super::external)?;
    panes.push(block);
    Ok(TiledLayout::Pane { pane: index })
}
