//! Lua action parameters, their prompts and the conversion of command arguments.

use super::{Error, Result};
use crate::lua;
use kade_protocol::api::client::prompt;
use kade_protocol::api::client::prompt::{Choice, MAX_ITEMS, Pick, PromptError};
use mlua::{Lua, Table, Value};
use std::collections::BTreeMap;
use std::sync::Arc;

/// One step of a local action. Arguments appear in name order, followed by any confirmation.
#[derive(Debug)]
pub enum Prompt {
    /// Ask for a string or a signed integer.
    Text {
        /// Key in the Lua argument table.
        name: String,
        /// Question to display above the field.
        label: String,
        /// Initial value selected for replacement.
        default: Option<String>,
        /// Require a signed 64-bit integer before advancing.
        integer: bool,
        /// Hint for an empty field.
        placeholder: Option<String>,
        /// Optional name for the submit button.
        confirm: Option<String>,
    },
    /// Select a value from the same validated rows used for direct action calls.
    Choice {
        /// Key in the Lua argument table.
        name: String,
        /// Choice IDs and selection rules shared with the argument parser.
        pick: Arc<Pick>,
        /// Zero-based initial cursor position before any filter is applied.
        selected: usize,
    },
    /// Final question. The action runs only after explicit confirmation.
    Confirm(String),
}

impl Prompt {
    /// Question to show above the current step, including the title of a choice list.
    #[must_use]
    pub fn label(&self) -> &str {
        match self {
            Self::Text { label, .. } | Self::Confirm(label) => label,
            Self::Choice { pick, .. } => &pick.title,
        }
    }
}

pub(super) fn label(value: &Value) -> Result<String> {
    let text = lua::string(value)?;
    prompt::check_label(&text)?;
    Ok(text)
}

fn choices(value: &Value) -> Result<Vec<Choice>> {
    let items = lua::array(value, MAX_ITEMS)?;
    if items.is_empty() {
        return Err(PromptError::Empty.into());
    }
    items.iter().map(choice).collect()
}

fn choice(value: &Value) -> Result<Choice> {
    if matches!(value, Value::String(_)) {
        return Ok(Choice::Plain(label(value)?));
    }

    let mut id = None;
    let mut title = None;
    let mut subtitle = None;
    let mut detail = None;
    let mut icon = None;
    let mut selected = false;

    for (key, value) in lua::entries(lua::table(value)?)? {
        match key.as_str() {
            "id" => id = Some(label(&value)?),
            "title" => title = Some(label(&value)?),
            "subtitle" => subtitle = Some(label(&value)?),
            "detail" => detail = Some(label(&value)?),
            "icon" => icon = Some(label(&value)?),
            "selected" => selected = lua::boolean(&value)?,
            _ => return Err(Error::UnknownField("choice", key)),
        }
    }

    Ok(Choice::Item {
        id: id.ok_or(Error::Missing("choice ID"))?,
        title,
        subtitle,
        detail,
        icon,
        selected,
    })
}

/// An explicit action argument from the CLI or desktop, before conversion to a Lua value.
pub enum Argument {
    /// One value to parse according to the declared parameter type.
    Text(String),
    /// IDs in their original order for a multiple-choice parameter.
    Selection(Vec<String>),
}

enum Parameter {
    Choice(Arc<Pick>, Option<String>),
    String(Option<String>),
    Integer(Option<i64>),
    Boolean(Option<bool>),
}

#[derive(Default)]
pub(super) struct Parameters {
    fields: BTreeMap<String, Parameter>,
    prompts: Vec<Prompt>,
}

impl Parameters {
    pub(super) fn parse(table: &Table) -> Result<Self> {
        let mut fields = BTreeMap::new();

        let mut prompts = Vec::new();

        for (name, value) in lua::entries(table)? {
            if name.trim().is_empty()
                || name.len() > 80
                || name.contains('=')
                || !prompt::valid_input(&name)
            {
                return Err(Error::InvalidName("argument", name));
            }

            let (parameter, prompt) =
                Parameter::parse(&name, &value).map_err(|e| e.at(format!("argument {name:?}")))?;
            fields.insert(name, parameter);
            if let Some(prompt) = prompt {
                prompts.push(prompt);
            }
        }

        Ok(Self { fields, prompts })
    }

    pub(super) fn confirm(&mut self, label: String) {
        self.prompts.push(Prompt::Confirm(label));
    }

    pub(super) fn prompts(&self) -> &[Prompt] {
        &self.prompts
    }

    pub(super) fn apply(
        &self,
        lua: &Lua,
        input: &Table,
        mut arguments: BTreeMap<String, Argument>,
    ) -> Result<()> {
        for name in arguments.keys() {
            if !self.fields.contains_key(name) {
                return Err(Error::Unknown("argument", name.clone()));
            }
        }

        if !self.fields.is_empty() {
            let args = lua.create_table()?;
            for (name, parameter) in &self.fields {
                let value = parameter.value(lua, name, arguments.remove(name))?;
                args.raw_set(name.as_str(), value)?;
            }

            input.raw_set("args", args)?;
        }

        Ok(())
    }
}

impl Parameter {
    fn with_default(kind: &str, default: &Value) -> Result<Self> {
        Ok(match (kind, default) {
            ("string", Value::Nil) => Self::String(None),
            ("string", Value::String(_)) => Self::String(Some(lua::string(default)?)),
            ("integer", Value::Nil) => Self::Integer(None),
            ("integer", Value::Integer(n)) => Self::Integer(Some(*n)),
            ("boolean", Value::Nil) => Self::Boolean(None),
            ("boolean", Value::Boolean(b)) => Self::Boolean(Some(*b)),
            (kind @ ("string" | "integer" | "boolean"), _) => {
                return Err(Error::DefaultType(kind.to_owned()));
            }
            (kind, _) => return Err(Error::Unknown("argument type", kind.to_owned())),
        })
    }

    fn parse(name: &str, value: &Value) -> Result<(Self, Option<Prompt>)> {
        let mut prompt = None;
        let mut options = None;
        let mut kind = None;
        let mut pick = Pick::default();
        let mut default = Value::Nil;

        for (field, value) in lua::entries(lua::table(value)?)? {
            match field.as_str() {
                "type" => kind = Some(lua::string(&value)?),
                "default" => default = value,
                "prompt" => prompt = Some(label(&value)?),
                "choices" => options = Some(choices(&value)?),
                "multiple" => pick.multiple = lua::boolean(&value)?,
                "allow_other" => pick.allow_other = lua::boolean(&value)?,
                "placeholder" => pick.placeholder = Some(label(&value)?),
                "confirm" => pick.confirm = Some(label(&value)?),
                "value" => pick.value = Some(lua::string(&value)?),
                _ => return Err(Error::UnknownField("argument", field)),
            }
        }

        let kind = kind.ok_or(Error::Missing("argument type"))?;
        let mut parameter = Self::with_default(&kind, &default)?;
        if options.is_none() && (pick.multiple || pick.allow_other || pick.value.is_some()) {
            return Err(Error::Constraint(
                "multiple, allow_other and value require choices",
            ));
        }
        if pick.multiple && !matches!(default, Value::Nil) {
            return Err(Error::Constraint(
                "Set selected on individual choices for multiple selection",
            ));
        }

        if prompt.is_none()
            && options.is_none()
            && pick.placeholder.is_none()
            && pick.confirm.is_none()
            && !matches!(default, Value::Nil)
        {
            return Ok((parameter, None));
        }

        if options.is_some() && !matches!(parameter, Self::String(_)) {
            return Err(Error::Constraint("Only string arguments accept choices"));
        }

        let label = prompt.unwrap_or_else(|| name.to_owned());
        let name = name.to_owned();
        let default = match default {
            Value::String(_) => Some(lua::string(&default)?),
            Value::Integer(n) => Some(n.to_string()),
            Value::Boolean(b) => Some(b.to_string()),
            _ => None,
        };

        if matches!(parameter, Self::Boolean(_)) {
            options = Some(vec![
                Choice::Plain("false".into()),
                Choice::Plain("true".into()),
            ]);
        }

        let prompt = if let Some(values) = options {
            let selected = match default {
                Some(value) => values
                    .iter()
                    .position(|option| option.id() == value)
                    .ok_or(Error::Constraint("Default must be one of the choices"))?,
                None => 0,
            };

            pick.items = values;
            pick.title = label;
            pick.validate()?;

            let pick = Arc::new(pick);
            if let Self::String(default) = parameter {
                parameter = Self::Choice(Arc::clone(&pick), default);
            }

            Prompt::Choice {
                name,
                pick,
                selected,
            }
        } else {
            if default.as_deref().is_some_and(|s| !prompt::valid_input(s)) {
                return Err(PromptError::InitialValue.into());
            }

            Prompt::Text {
                name,
                label,
                default,
                integer: matches!(parameter, Self::Integer(_)),
                placeholder: pick.placeholder,
                confirm: pick.confirm,
            }
        };

        Ok((parameter, Some(prompt)))
    }

    fn value(&self, lua: &Lua, name: &str, argument: Option<Argument>) -> Result<Value> {
        if let Self::Choice(pick, _) = self
            && pick.multiple
        {
            let ids = match argument {
                Some(Argument::Selection(ids)) => ids,
                Some(Argument::Text(_)) => {
                    return Err(Error::Argument(
                        "Expected a list of IDs for",
                        name.to_owned(),
                    ));
                }
                None => pick
                    .items
                    .iter()
                    .filter(|item| item.selected())
                    .map(|item| item.id().to_owned())
                    .collect(),
            };
            if !pick.accepts_selection(&ids) {
                return Err(Error::Argument("Invalid selection for", name.to_owned()));
            }

            return Ok(Value::Table(lua.create_sequence_from(ids)?));
        }

        let text = match argument {
            Some(Argument::Selection(_)) => {
                return Err(Error::Argument("Expected one value for", name.to_owned()));
            }
            Some(Argument::Text(text)) => Some(text),
            None => None,
        };

        if let (Self::Choice(pick, _), Some(text)) = (self, &text)
            && !pick.allow_other
            && !pick.items.iter().any(|item| item.id() == text)
        {
            return Err(Error::Argument("Invalid choice for", name.to_owned()));
        }

        Ok(match (self, text) {
            (Self::String(Some(s)) | Self::Choice(_, Some(s)), None) => {
                Value::String(lua.create_string(s)?)
            }
            (Self::Integer(Some(n)), None) => Value::Integer(*n),
            (Self::Boolean(Some(b)), None) => Value::Boolean(*b),
            (_, None) => return Err(Error::Argument("Missing required", name.to_owned())),

            (Self::String(_) | Self::Choice(_, _), Some(s)) => {
                if s.len() > crate::MAX_SOURCE_BYTES {
                    return Err(Error::StringLimit);
                }
                Value::String(lua.create_string(s)?)
            }
            (Self::Integer(_), Some(s)) => Value::Integer(
                s.parse()
                    .map_err(|source| Error::IntegerArgument(name.to_owned(), source))?,
            ),
            (Self::Boolean(_), Some(s)) => Value::Boolean(
                s.parse()
                    .map_err(|source| Error::BooleanArgument(name.to_owned(), source))?,
            ),
        })
    }
}
