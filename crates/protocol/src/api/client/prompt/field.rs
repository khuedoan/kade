use super::PromptError;
use serde::{Deserialize, Serialize};

/// UTF-8 byte limit for initial text, filters, and typed answers.
pub const MAX_INPUT_BYTES: usize = 1024;

/// An editable, single-line prompt. The desktop asks for consent before text entry.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Field {
    /// Question shown above the input field.
    pub title: String,
    /// Hint shown when the field is empty.
    pub placeholder: Option<String>,
    /// Initial text. The desktop selects it for replacement.
    pub value: Option<String>,
    /// Label of the submit button. Omit for the default action.
    pub confirm: Option<String>,
    /// Maximum response time in seconds, from 1 through 3,600. Omit for two minutes.
    pub timeout: Option<u32>,
}

impl Field {
    pub(super) fn validate(&self) -> Result<(), PromptError> {
        FieldRef {
            title: &self.title,
            placeholder: self.placeholder.as_deref(),
            value: self.value.as_deref(),
            confirm: self.confirm.as_deref(),
            timeout: self.timeout,
        }
        .validate()
    }
}

pub(super) struct FieldRef<'prompt> {
    pub(super) title: &'prompt str,
    pub(super) placeholder: Option<&'prompt str>,
    pub(super) value: Option<&'prompt str>,
    pub(super) confirm: Option<&'prompt str>,
    pub(super) timeout: Option<u32>,
}

impl FieldRef<'_> {
    pub(super) fn validate(self) -> Result<(), PromptError> {
        if self
            .timeout
            .is_some_and(|seconds| !(1..=3600).contains(&seconds))
        {
            return Err(PromptError::Timeout);
        }
        if self.value.is_some_and(|value| !valid_input(value)) {
            return Err(PromptError::InitialValue);
        }
        check_label(self.title)?;
        for label in [self.placeholder, self.confirm].into_iter().flatten() {
            check_label(label)?;
        }
        Ok(())
    }
}

/// Check a label shared by local actions and host prompts.
///
/// # Errors
/// Reject blank text, more than 256 UTF-8 bytes, control characters, line breaks, or
/// directional formatting controls.
pub fn check_label(text: &str) -> Result<(), PromptError> {
    if text.trim().is_empty() || text.len() > 256 || !valid_line(text) {
        return Err(PromptError::Label);
    }
    Ok(())
}

pub(super) fn valid_line(value: &str) -> bool {
    !value.chars().any(|ch| {
        ch.is_control()
            || matches!(
                ch,
                '\u{061c}'
                    | '\u{200e}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}'
                    | '\u{2066}'..='\u{2069}'
            )
    })
}

/// Accept a single line of at most [`MAX_INPUT_BYTES`] bytes, including an empty string. Reject
/// controls that can reorder or split the displayed text.
#[must_use]
pub fn valid_input(value: &str) -> bool {
    value.len() <= MAX_INPUT_BYTES && valid_line(value)
}
