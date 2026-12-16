//! Configuration file loading and the restricted Lua environment.

mod action;
pub mod activity;
pub(crate) mod bindings;
mod config;
mod error;
pub mod panel;
mod parameter;
mod settings;
mod source;

pub use action::{ActionContext, Effect};
pub use config::Config;
pub use error::Error;
pub(crate) use error::Result;
pub use parameter::{Argument, Prompt};
pub use settings::{
    ActivityGroup, CloseConfirmation, HostTabLimit, LastTabAction, MacIcon, SessionLimit,
    SessionTabLimit, SidebarPosition, TabTitle, Terminal, TerminalLimit, Workspace,
};
pub use source::{MAX_SOURCE_BYTES, read_source};

use mlua::chunk::ChunkMode;
use mlua::{Function, HookTriggers, IntoLuaMulti, Lua, LuaOptions, StdLib, Table, Value};
use std::collections::BTreeMap;
use std::fmt::Display;

const MEMORY_BYTES: usize = 8 * 1024 * 1024;
const INSTRUCTIONS: u32 = 1_000_000;

pub(super) fn load(source: &str) -> Result<(Lua, Value)> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(Error::SourceLimit);
    }
    let lua = Lua::new_with(
        StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8,
        LuaOptions::default(),
    )?;
    lua.set_memory_limit(MEMORY_BYTES)?;
    let env = environment(&lua)?;
    let chunk = lua
        .load(source)
        .set_name("@config.lua")
        .set_mode(ChunkMode::Text)
        .set_environment(env)
        .into_function()?;
    let settings = Callback::new(&lua, chunk).call(())?;
    Ok((lua, settings))
}

fn environment(lua: &Lua) -> Result<Table> {
    let globals = lua.globals();
    let env = lua.create_table()?;
    for name in [
        "assert", "error", "ipairs", "next", "pairs", "select", "tonumber", "tostring", "type",
        "math", "utf8",
    ] {
        env.raw_set(name, globals.raw_get::<Value>(name)?)?;
    }
    // Native loops do not run the instruction hook. String methods share the library table.
    for (name, allowed) in [
        (
            "string",
            &[
                "byte", "char", "format", "len", "lower", "reverse", "sub", "upper",
            ][..],
        ),
        (
            "table",
            &["concat", "insert", "pack", "remove", "sort", "unpack"][..],
        ),
    ] {
        let library = globals.raw_get::<Table>(name)?;
        for key in library.pairs::<String, Value>() {
            let (key, _) = key?;
            if !allowed.contains(&key.as_str()) {
                library.raw_remove(key)?;
            }
        }
        env.raw_set(name, library)?;
    }
    Ok(env)
}

pub(super) struct Callback {
    pub(super) lua: Lua,
    function: Function,
}

impl Callback {
    pub(super) fn new(lua: &Lua, function: Function) -> Self {
        Self {
            lua: lua.clone(),
            function,
        }
    }

    pub(super) fn call(&self, args: impl IntoLuaMulti) -> Result<Value> {
        let Self { lua, function } = self;
        lua.set_hook(
            HookTriggers::new().every_nth_instruction(INSTRUCTIONS),
            |_, _| {
                Err(mlua::Error::runtime(
                    "Lua execution exceeded its instruction budget",
                ))
            },
        )?;
        let result = function.call(args);
        lua.remove_hook();
        Ok(result?)
    }
}

pub(super) fn array(value: &Value, limit: usize) -> Result<Vec<Value>> {
    let mut items = BTreeMap::new();
    for pair in table(value)?.pairs::<Value, Value>() {
        let (key, value) = pair?;
        let Value::Integer(index) = key else {
            return Err(Error::Array(limit));
        };

        let index = usize::try_from(index).map_err(|_| Error::Array(limit))?;
        if !(1..=limit).contains(&index) {
            return Err(Error::Array(limit));
        }
        items.insert(index, value);
    }

    if !items.keys().copied().eq(1..=items.len()) {
        return Err(Error::Constraint("Array has missing items"));
    }

    Ok(items.into_values().collect())
}

pub(super) fn table(value: &Value) -> Result<&Table> {
    match value {
        Value::Table(table) => Ok(table),
        _ => Err(Error::Type("table", value.type_name())),
    }
}

pub(super) fn string(value: &Value) -> Result<String> {
    match value {
        Value::String(value) => {
            if value.as_bytes().len() > MAX_SOURCE_BYTES {
                return Err(Error::StringLimit);
            }
            Ok(value.to_str()?.to_owned())
        }
        _ => Err(Error::Type("string", value.type_name())),
    }
}

pub(super) fn integer<T>(value: &Value, min: T, max: T) -> Result<T>
where
    T: Copy + TryFrom<i64> + PartialOrd + Display,
{
    if let Value::Integer(n) = value
        && let Ok(n) = T::try_from(*n)
        && n >= min
        && n <= max
    {
        return Ok(n);
    }

    Err(Error::Integer(min.to_string(), max.to_string()))
}

pub(super) fn boolean(value: &Value) -> Result<bool> {
    match value {
        Value::Boolean(value) => Ok(*value),
        _ => Err(Error::Type("boolean", value.type_name())),
    }
}

pub(super) fn entries(table: &Table) -> Result<BTreeMap<String, Value>> {
    table
        .pairs::<Value, Value>()
        .map(|pair| {
            let (key, value) = pair?;
            Ok((string(&key)?, value))
        })
        .collect()
}
