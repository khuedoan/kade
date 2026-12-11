use super::ApiRequest;
use crate::api::block::{Program, ProgramError};
use crate::api::session::{InitialLayout, InitialWindow};
use crate::api::window::{PanePercent, SplitAnchor, SplitRatio};
use crate::{ErrorCode, ProcessRef, WindowId};
use kade_session::ID_INPUT_ERROR;
use serde::Deserialize;
use serde_value::{DeserializerError, Value};
use std::collections::BTreeMap;
use std::fmt::{self, Display};

/// A public JSON input error. It contains only supported names and rules.
#[derive(Debug, thiserror::Error)]
pub struct RequestError {
    operation: Option<&'static str>,
    issue: Issue,
}

#[derive(Debug)]
enum Issue {
    Json,
    Object,
    Envelope,
    Operation,
    UnknownOperation,
    Missing(&'static str),
    UnknownFields(&'static [&'static str]),
    UnknownChoice(&'static [&'static str]),
    Rule(&'static str),
    Fields,
}

impl ApiRequest {
    /// Decode a workspace command. The diagnostic omits input keys and values.
    ///
    /// # Errors
    /// Reject incomplete JSON, unsupported operations and invalid command fields.
    pub fn from_json(bytes: &[u8]) -> Result<Self, RequestError> {
        serde_json::from_slice(bytes).map_err(|_| RequestError::describe_json(bytes))
    }
}

impl RequestError {
    /// Stable rejection code for a malformed command or unsupported operation.
    #[must_use]
    pub const fn code(&self) -> ErrorCode {
        match self.issue {
            Issue::UnknownOperation => ErrorCode::UnknownOperation,
            _ => ErrorCode::InvalidRequest,
        }
    }

    pub(crate) const fn checked_envelope() -> Self {
        Self::new(Issue::Envelope)
    }

    pub(crate) fn describe_json(bytes: &[u8]) -> Self {
        #[derive(Deserialize)]
        struct Operation {
            op: String,
        }

        let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
            return Self::new(Issue::Json);
        };
        let Value::Map(fields) = &value else {
            return Self::new(Issue::Object);
        };
        let Ok(Operation { op }) = serde_json::from_slice(bytes) else {
            return Self::new(Issue::Operation);
        };
        let Some(&operation) = ApiRequest::METHODS.iter().find(|method| **method == op) else {
            return Self::new(Issue::UnknownOperation);
        };

        let nested = nested_issue(operation, fields);
        let issue = ApiRequest::diagnose_fields(operation, value)
            .and_then(Issue::from_fields)
            .or(nested)
            .unwrap_or(Issue::Fields);

        Self {
            operation: Some(operation),
            issue,
        }
    }

    const fn new(issue: Issue) -> Self {
        Self {
            operation: None,
            issue,
        }
    }
}

impl Display for RequestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self.code() {
            ErrorCode::UnknownOperation => "method_not_found",
            _ => "bad_request",
        };
        write!(formatter, "[{label}] ")?;
        if let Some(op) = self.operation {
            write!(formatter, "`{op}`. ")?;
        }
        match self.issue {
            Issue::Json => formatter.write_str("Expected one complete JSON command"),
            Issue::Object => formatter.write_str("Expected a JSON object with an `op` field"),
            Issue::Envelope => {
                formatter.write_str("Expected a valid `protocol`, `epoch`, and `command`")
            }
            Issue::Operation => formatter.write_str("Set `op` to a supported operation"),
            Issue::UnknownOperation => {
                formatter.write_str("Unknown workspace operation. Use `kade api methods`")
            }
            Issue::Missing(name) => write!(formatter, "Missing required field `{name}`"),
            Issue::UnknownFields(names) => write!(
                formatter,
                "Unsupported field. The supported fields are `{}`",
                names.join("`, `")
            ),
            Issue::UnknownChoice(names) => write!(
                formatter,
                "Unsupported value. Use one of `{}`",
                names.join("`, `")
            ),
            Issue::Rule(rule) => formatter.write_str(rule),
            Issue::Fields => formatter
                .write_str("Invalid command fields. Check the field names, types, and values"),
        }
    }
}

impl Issue {
    fn from_fields(error: DeserializerError) -> Option<Self> {
        match error {
            DeserializerError::MissingField(name) => Some(Self::Missing(name)),
            DeserializerError::UnknownField(_, names) if !names.is_empty() => {
                Some(Self::UnknownFields(names))
            }
            DeserializerError::UnknownVariant(_, names) if !names.is_empty() => {
                Some(Self::UnknownChoice(names))
            }
            DeserializerError::Custom(message) => Some(Self::Rule(match message.as_str() {
                SplitRatio::RANGE_ERROR => SplitRatio::RANGE_ERROR,
                PanePercent::INPUT_ERROR => PanePercent::INPUT_ERROR,
                ProgramError::MISSING_MESSAGE => {
                    "Set `argv` to an array that starts with a nonempty program name"
                }
                ID_INPUT_ERROR => ID_INPUT_ERROR,
                _ => return None,
            })),
            _ => None,
        }
    }
}

fn field<'a>(fields: &'a BTreeMap<Value, Value>, name: &str) -> Option<&'a Value> {
    fields.get(&Value::String(name.into()))
}

fn nested_issue(operation: &str, fields: &BTreeMap<Value, Value>) -> Option<Issue> {
    match operation {
        "window.split" | "window.launch" => anchor_issue(field(fields, "target")?),
        "block.move" => anchor_issue(field(fields, "to")?),
        "window.build" => window_issue(field(fields, "window")?),
        "session.create" => match field(fields, "initial_windows")? {
            Value::Seq(windows) => windows.iter().find_map(window_issue),
            _ => None,
        },
        _ => None,
    }
}

fn anchor_issue(target: &Value) -> Option<Issue> {
    let Value::Map(fields) = target else {
        return None;
    };
    let anchor = field(fields, "anchor").or_else(|| field(fields, "after"))?;
    SplitAnchor::<ProcessRef>::deserialize(anchor.clone())
        .err()
        .map(|_| {
            Issue::Rule("Set `anchor` to a process address or a group with `first` and `second`")
        })
}

fn window_issue(window: &Value) -> Option<Issue> {
    let Value::Map(fields) = window else {
        return None;
    };
    if InitialWindow::deserialize(window.clone()).is_ok() {
        return None;
    }
    if let Some(id) = field(fields, "id")
        && Option::<WindowId>::deserialize(id.clone()).is_err()
    {
        return Some(Issue::Rule(ID_INPUT_ERROR));
    }
    let error = field(fields, "layout").map_or_else(
        || field(fields, "argv").and_then(|argv| Program::deserialize(argv.clone()).err()),
        |layout| InitialLayout::deserialize(layout.clone()).err(),
    );
    error.and_then(Issue::from_fields).or(Some(Issue::Rule(
        "For an initial window, use `id` and `name` with either `layout` or terminal fields `cwd`, `argv` and `options`",
    )))
}
