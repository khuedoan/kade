//! Register and invoke Lua callbacks with checked inputs and one optional effect.

use super::parameter::{self, Argument, Parameters, Prompt};
use super::{Error, Result};
use crate::lua::{self, Callback};
use mlua::{Lua, Value};
use std::collections::BTreeMap;

/// The single effect an action can request from its caller.
#[derive(Debug, PartialEq, Eq)]
pub enum Effect {
    /// Write up to 64 KiB to the pane.
    Send(Vec<u8>),
    /// Request a command by its UTF-8 name.
    Command(String),
}

/// Identifiers supplied to an action at invocation time.
#[derive(Clone, Copy)]
pub struct ActionContext<'target> {
    /// Target pane, if one is available.
    pub pane: Option<&'target str>,
    /// Host associated with the target, if known.
    pub host: Option<&'target str>,
}

impl Effect {
    fn parse(result: &Value) -> Result<Option<Self>> {
        if matches!(result, Value::Nil) {
            return Ok(None);
        }

        let mut effect = None;
        for (name, value) in lua::entries(lua::table(result)?)? {
            if effect.is_some() {
                return Err(Error::Constraint("An action must return one effect"));
            }
            let Value::String(bytes) = &value else {
                return Err(Error::EffectType(name));
            };

            effect = Some(match name.as_str() {
                "send" => {
                    if bytes.as_bytes().len() > 65_536 {
                        return Err(Error::Constraint("An action can send up to 64 KiB"));
                    }

                    Self::Send(bytes.as_bytes().to_vec())
                }
                "command" => Self::Command(lua::string(&value)?),
                _ => return Err(Error::Unknown("action effect", name)),
            });
        }

        Ok(effect)
    }
}

pub(super) struct Action {
    function: Callback,
    parameters: Parameters,
}

impl Action {
    pub(super) fn parse(lua: &Lua, value: Value) -> Result<Self> {
        let mut parameters = Parameters::default();
        let mut confirm = None;
        let function = match value {
            Value::Function(function) => function,
            Value::Table(spec) => {
                let mut run = None;
                for (field, value) in lua::entries(&spec)? {
                    match field.as_str() {
                        "run" => run = value.as_function().cloned(),
                        "confirm" => confirm = Some(parameter::label(&value)?),
                        "args" => parameters = Parameters::parse(lua::table(&value)?)?,
                        _ => return Err(Error::UnknownField("action", field)),
                    }
                }

                run.ok_or(Error::Constraint("Action requires a run function"))?
            }
            _ => return Err(Error::Constraint("Expected a function or an action table")),
        };

        if let Some(label) = confirm {
            parameters.confirm(label);
        }

        Ok(Self {
            function: Callback::new(lua, function),
            parameters,
        })
    }

    pub(super) fn prompts(&self) -> &[Prompt] {
        self.parameters.prompts()
    }

    pub(super) fn run(
        &self,
        context: ActionContext<'_>,
        arguments: BTreeMap<String, Argument>,
    ) -> Result<Option<Effect>> {
        let lua = &self.function.lua;
        let input = lua.create_table()?;
        input.raw_set("pane", context.pane)?;
        input.raw_set("host", context.host)?;
        self.parameters.apply(lua, &input, arguments)?;
        Effect::parse(&self.function.call(input)?)
    }
}

#[cfg(test)]
mod tests;
