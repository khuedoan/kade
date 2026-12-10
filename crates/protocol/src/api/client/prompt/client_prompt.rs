use super::field::{self, Field};
use super::{Pick, PromptError};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Maximum number of options in a simple choice prompt.
pub const MAX_CHOICES: usize = 48;

/// A question for a desktop. Validate it before display and check the reply with
/// [`Self::accepts`].
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientPrompt {
    /// Edit a value with optional initial text and custom controls.
    Field(Field),
    /// Search by ID or description and return the selected IDs or typed alternative.
    Pick(Pick),

    /// Ask for a single line with default controls.
    Input {
        /// Question of at most 128 UTF-8 bytes.
        label: String,
    },
    /// Return one of a short list of labels.
    Choose {
        /// Question of at most 128 UTF-8 bytes.
        label: String,
        /// One through [`MAX_CHOICES`] distinct labels. The selected label is the answer.
        choices: Vec<String>,
    },
    /// Ask a yes or no question.
    Confirm {
        /// Question of at most 128 UTF-8 bytes.
        label: String,
    },
}

/// Successful response to a script prompt. Cancellation has no answer value.
#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub enum PromptAnswer {
    /// Checked IDs in original list order. An empty list means the user selected no rows.
    Multiple(Vec<String>),
    /// Typed alternative to a picker ID.
    Other {
        /// Nonblank line the user explicitly submitted.
        text: String,
    },
    /// A field value, simple choice label, or selected picker ID.
    Text(String),
    /// The response to a yes or no question.
    Confirm(bool),
}

impl ClientPrompt {
    /// Time limit in seconds, with a two-minute default for all prompt kinds.
    #[must_use]
    pub fn timeout(&self) -> u32 {
        match self {
            Self::Pick(pick) => pick.timeout,
            Self::Field(field) => field.timeout,
            Self::Input { .. } | Self::Confirm { .. } | Self::Choose { .. } => None,
        }
        .unwrap_or(120)
    }

    /// Check the request against the limits of the selected prompt type.
    ///
    /// # Errors
    /// Reject invalid labels, initial values, timeouts, or choices before the desktop opens the
    /// prompt.
    pub fn validate(&self) -> Result<(), PromptError> {
        let valid_label =
            |text: &str| !text.trim().is_empty() && text.len() <= 128 && field::valid_line(text);

        let label = match self {
            Self::Field(field) => return field.validate(),
            Self::Pick(pick) => return pick.validate(),
            Self::Input { label } | Self::Confirm { label } => label,
            Self::Choose { label, choices } => {
                let mut unique = HashSet::new();
                if !(1..=MAX_CHOICES).contains(&choices.len())
                    || choices
                        .iter()
                        .any(|value| !valid_label(value) || !unique.insert(value.trim()))
                {
                    return Err(PromptError::Choices);
                }
                label
            }
        };

        if !valid_label(label) {
            return Err(PromptError::Prompt);
        }
        Ok(())
    }

    /// Check answer type, membership, and input limits against a validated question.
    #[must_use]
    pub fn accepts(&self, answer: &PromptAnswer) -> bool {
        match (self, answer) {
            (Self::Pick(pick), PromptAnswer::Multiple(ids)) => pick.accepts_selection(ids),
            (Self::Pick(pick), PromptAnswer::Other { text }) => {
                pick.allow_other && !text.trim().is_empty() && field::valid_input(text)
            }
            (Self::Pick(pick), PromptAnswer::Text(id)) => {
                !pick.multiple && pick.items.iter().any(|item| item.id() == id)
            }

            (Self::Input { .. } | Self::Field(_), PromptAnswer::Text(text)) => {
                field::valid_input(text)
            }
            (Self::Choose { choices, .. }, PromptAnswer::Text(text)) => choices.contains(text),
            (Self::Confirm { .. }, PromptAnswer::Confirm(_)) => true,
            _ => false,
        }
    }
}
