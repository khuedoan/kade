mod copy;
mod objects;
mod schedule;

use super::Destination;
use anyhow::{Context as _, Result};
use kade_client::api::{read_event, request_id};
use kade_protocol::ProcessRef;
use kade_protocol::api::client::prompt::{ClientPrompt, MAX_CHOICES, MAX_ITEMS};
use kade_protocol::api::request::{ApiRequest, ClientRequest, ServerRequest};
use mlua::chunk::ChunkMode;
use mlua::{Lua, LuaSerdeExt as _, Table, Value};
use std::fmt::Display;
use std::{env, fs, io};

fn external(error: impl Display) -> mlua::Error {
    mlua::Error::runtime(format!("{error:#}"))
}

#[derive(clap::Args)]
pub(crate) struct Script {
    /// Evaluate the first argument as source text instead of reading a file.
    #[arg(short = 'e')]
    inline: bool,
    /// Script path, - for standard input, or inline source. Remaining arguments go to the script.
    #[arg(
        required = true,
        trailing_var_arg = true,
        value_name = "SCRIPT_OR_CODE",
        allow_hyphen_values = true
    )]
    args: Vec<String>,
}

pub(super) fn run(destination: &Destination, options: Script) -> Result<()> {
    use std::io::Read as _;

    let mut args = options.args.into_iter();
    let source = args.next().context("Missing Lua source")?;
    let (script, name) = if options.inline {
        (source.into_bytes(), "=(command line)".to_owned())
    } else if source == "-" {
        let mut script = Vec::new();
        io::stdin().read_to_end(&mut script)?;
        (script, "=stdin".into())
    } else {
        (
            fs::read(&source).with_context(|| format!("Cannot read Lua script {source}"))?,
            format!("@{source}"),
        )
    };

    let lua = Lua::new();
    lua.set_app_data(destination.clone());
    let schedule = configure(&lua, args.as_slice())?;
    lua.load(&script)
        .set_name(name)
        .set_mode(ChunkMode::Text)
        .exec()?;
    schedule.run(&lua)?;
    Ok(())
}

fn check_list(items: &Table, limit: usize) -> mlua::Result<()> {
    let len = items.raw_len();
    if len > limit {
        return Err(external(format!("Expected at most {limit} items")));
    }

    // Lua's length operator can skip holes. Serde can omit non-sequence keys.
    let indexes = 1..=i64::try_from(len).map_err(external)?;
    let mut count = 0;
    for pair in items.pairs::<Value, Value>() {
        if !matches!(pair?.0, Value::Integer(index) if indexes.contains(&index)) {
            return Err(external("Expected an array"));
        }

        count += 1;
    }

    if count != len {
        return Err(external("Array has missing items"));
    }

    Ok(())
}

fn configure(lua: &Lua, args: &[String]) -> mlua::Result<schedule::EventLoop> {
    let kade = lua.create_table()?;
    kade.set(
        "args",
        lua.create_sequence_from(args.iter().map(String::as_str))?,
    )?;
    kade.set("cwd", env::current_dir().map_err(external)?.to_str())?;
    kade.set("null", lua.null())?;
    kade.set("cp", lua.create_function_mut(copy::copy)?)?;
    kade.set("ui", desktop(lua)?)?;

    kade.set(
        "request_id",
        lua.create_function(|lua, ()| lua.to_value(&request_id()))?,
    )?;
    kade.set(
        "request",
        lua.create_function(|lua, value: Value| {
            let command: ApiRequest = lua.from_value(value)?;
            let response = host(lua).query(&command).map_err(external)?;

            let result = lua.create_table()?;
            result.set("records", lua.to_value(&response.records)?)?;
            result.set("output", lua.create_string(&response.output)?)?;
            result.set("code", response.code)?;
            Ok(result)
        })?,
    )?;

    kade.set(
        "whoami",
        lua.create_function(|lua, ()| {
            let host = host(lua);
            let snapshot = host.catalog().map_err(external)?.first;
            lua.to_value(&super::inspect::identity(&host, &snapshot).map_err(external)?)
        })?,
    )?;

    kade.set(
        "catalog",
        lua.create_function(|lua, ()| lua.to_value(&host(lua).catalog().map_err(external)?.first))?,
    )?;

    kade.set(
        "subscribe",
        lua.create_function(|lua, options: Option<Table>| {
            let ports = options
                .map(|options| objects::terminal_target(&host(lua), options.get("ports")?))
                .transpose()?;
            let stream = subscribe(&host(lua), ports).map_err(external)?;
            let mut reader = io::BufReader::new(stream.read);
            let writer = stream.write;
            lua.create_function_mut(move |lua, ()| {
                let _writer = &writer;
                lua.to_value(&next_event(&mut reader).map_err(external)?)
            })
        })?,
    )?;

    kade.set(
        "events",
        lua.create_function(|lua, ()| {
            let mut feed = host(lua).catalog().map_err(external)?;
            let mut first = Some(feed.first);
            lua.create_function_mut(move |lua, ()| {
                let snapshot = match first.take() {
                    Some(snapshot) => snapshot,
                    None => feed.updates.snapshot().map_err(external)?,
                };
                lua.to_value(&snapshot)
            })
        })?,
    )?;

    objects::install(lua, &kade)?;
    let schedule = schedule::EventLoop::install(lua, &kade)?;
    lua.globals().set("kade", kade)?;

    Ok(schedule)
}

fn desktop(lua: &Lua) -> mlua::Result<Table> {
    let ui = lua.create_table()?;

    ui.set(
        "action",
        lua.create_function(|lua, (invocation, client): (String, Option<String>)| {
            let request = super::client::desktop_command(&invocation).map_err(external)?;
            host(lua)
                .query(&ApiRequest::Client(ClientRequest::Action {
                    client,
                    request,
                }))
                .map_err(external)?;
            Ok(())
        })?,
    )?;

    ui.set(
        "input",
        lua.create_function(|lua, (value, client): (Value, Option<String>)| {
            let prompt = match value {
                Value::String(label) => ClientPrompt::Input {
                    label: label.to_str()?.to_owned(),
                },
                value => ClientPrompt::Field(lua.from_value(value)?),
            };
            ask(lua, client, prompt)
        })?,
    )?;

    ui.set(
        "pick",
        lua.create_function(|lua, (options, client): (Table, Option<String>)| {
            check_list(&options.get::<Table>("items")?, MAX_ITEMS)?;
            let pick = lua.from_value(Value::Table(options))?;
            ask(lua, client, ClientPrompt::Pick(pick))
        })?,
    )?;

    ui.set(
        "confirm",
        lua.create_function(|lua, (label, client): (String, Option<String>)| {
            ask(lua, client, ClientPrompt::Confirm { label })
        })?,
    )?;

    ui.set(
        "choose",
        lua.create_function(
            |lua, (label, values, client): (String, Table, Option<String>)| {
                check_list(&values, MAX_CHOICES)?;
                let choices = lua.from_value(Value::Table(values))?;
                ask(lua, client, ClientPrompt::Choose { label, choices })
            },
        )?,
    )?;

    Ok(ui)
}

fn ask(lua: &Lua, client: Option<String>, prompt: ClientPrompt) -> mlua::Result<mlua::MultiValue> {
    prompt.validate().map_err(external)?;

    let command = ApiRequest::Client(ClientRequest::Prompt { client, prompt });
    let response = host(lua).query(&command).map_err(external)?;

    let result = response
        .records
        .first()
        .ok_or_else(|| external("Missing desktop response"))?;
    if let Some(reason) = result["reason"].as_str() {
        return lua.pack_multi((Value::Nil, reason));
    }

    lua.pack_multi(lua.to_value(&result["value"])?)
}

fn host(lua: &Lua) -> mlua::AppDataRef<'_, Destination> {
    lua.app_data_ref()
        .expect("destination installed before running Lua")
}

fn subscribe(host: &Destination, ports: Option<ProcessRef>) -> Result<kade_client::Stream> {
    let request = ApiRequest::Server(ServerRequest::Events { ports });
    Ok(host.request(&request)?.into_stream()?)
}

fn next_event(stream: &mut dyn io::BufRead) -> Result<serde_json::Value> {
    let bytes = read_event(stream)?.context("Workspace event stream closed")?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::{Lua, MAX_ITEMS};

    #[test]
    fn lean_choice_indexes() -> mlua::Result<()> {
        let lua = Lua::new();
        let cases = include_str!("../../tests/fixtures/choice-indexes.tsv");
        assert_eq!(cases.lines().count(), 32);

        for case in cases.lines() {
            let (keys, expected) = case.split_once('\t').unwrap();
            let table = lua.create_table()?;
            for key in keys.split_whitespace().rev() {
                table.set(key.parse::<i64>().unwrap(), key)?;
            }

            assert_eq!(
                super::check_list(&table, MAX_ITEMS).is_ok(),
                expected.parse::<bool>().unwrap(),
                "{case}"
            );
        }

        Ok(())
    }
}
