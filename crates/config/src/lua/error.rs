use crate::shortcuts::ShortcutError;
use kade_protocol::api::client::prompt::PromptError;
use serde::de::value;
use std::num::ParseIntError;
use std::path::PathBuf;
use std::str::ParseBoolError;
use std::{io, result};
use thiserror::Error;

/// A configuration could not be read, validated or applied.
#[derive(Debug, Error)]
pub enum Error {
    /// The configuration file is inaccessible or contains invalid UTF-8.
    #[error("Cannot read {0}")]
    Read(PathBuf, #[source] io::Error),
    /// The source exceeds the input limit.
    #[error("Lua configuration exceeds 128 KiB")]
    SourceLimit,
    /// Lua could not compile or run the configuration.
    #[error(transparent)]
    Lua(#[from] mlua::Error),
    /// The shortcut map cannot be resolved.
    #[error("Invalid shortcuts")]
    Shortcut(#[from] ShortcutError),
    /// An action has an invalid question or set of choices.
    #[error(transparent)]
    Prompt(#[from] PromptError),
    /// An option is not a valid member of its enumeration.
    #[error(transparent)]
    Setting(#[from] value::Error),
    /// A nested failure with the location of the rejected value.
    #[error("Invalid {0}")]
    Invalid(String, #[source] Box<Self>),
    /// A value violates a configuration rule.
    #[error("{0}")]
    Constraint(&'static str),
    /// The named item does not exist in this part of the configuration.
    #[error("Unknown {0} {1:?}")]
    Unknown(&'static str, String),
    /// An argument or command name fails validation.
    #[error("Invalid {0} name {1:?}")]
    InvalidName(&'static str, String),
    /// A rendered panel exceeds its row or depth budget.
    #[error("Panel exceeds {1} {0}")]
    PanelLimit(&'static str, usize),
    /// A section contains an unsupported field.
    #[error("Unknown {0} field {1:?}")]
    UnknownField(&'static str, String),
    /// A required field is absent.
    #[error("Missing {0}")]
    Missing(&'static str),
    /// A Lua value has the wrong type.
    #[error("Expected a Lua {0}, got {1}")]
    Type(&'static str, &'static str),
    /// An array key is outside the allowed range.
    #[error("Expected an array of up to {0} items")]
    Array(usize),
    /// A text value exceeds the input limit.
    #[error("Lua string exceeds 128 KiB")]
    StringLimit,
    /// An integer value is out of range or has the wrong type.
    #[error("Expected an integer between {0} and {1}")]
    Integer(String, String),
    /// A decimal value is out of range.
    #[error("Expected a number between {0} and {1}")]
    Number(f64, f64),
    /// A command name would shadow a built-in.
    #[error("Lua command name {0:?} is reserved by Kade")]
    Reserved(String),
    /// Two commands use the same name.
    #[error("Duplicate panel or action name {0:?}")]
    Duplicate(String),
    /// An action returned the wrong value type.
    #[error("Action effect {0:?} must be a string")]
    EffectType(String),
    /// The default does not match the argument type.
    #[error("Default value must have type {0}")]
    DefaultType(String),
    /// An action argument is missing or fails its declared constraint.
    #[error("{0} argument {1:?}")]
    Argument(&'static str, String),
    /// An argument is not a signed integer.
    #[error("Argument {0:?} must be an integer")]
    IntegerArgument(String, #[source] ParseIntError),
    /// An argument is not a boolean.
    #[error("Argument {0:?} must be true or false")]
    BooleanArgument(String, #[source] ParseBoolError),
}

impl Error {
    pub(crate) fn at(self, field: impl Into<String>) -> Self {
        Self::Invalid(field.into(), Box::new(self))
    }
}

pub(crate) type Result<T> = result::Result<T, Error>;
