//! Questions and replies on a desktop control subscription.

mod client_prompt;
mod field;
mod picker;

pub use client_prompt::{ClientPrompt, MAX_CHOICES, PromptAnswer};
pub use field::{Field, MAX_INPUT_BYTES, check_label, valid_input};
pub use picker::{Choice, MAX_ITEMS, PICKER_ICONS, Pick};

/// A question that the desktop cannot display or answer unambiguously.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PromptError {
    /// The prompt does not fit on one line.
    #[error("Expected a single-line prompt of at most 128 bytes")]
    Prompt,
    /// A field or picker label failed validation.
    #[error("Expected a single line of text up to 256 bytes")]
    Label,
    /// The field would start with invalid user input.
    #[error("Invalid initial input")]
    InitialValue,
    /// The deadline is outside the allowed interval.
    #[error("Timeout must be 1 to 3600 seconds")]
    Timeout,
    /// The list has invalid or ambiguous answers.
    #[error("Expected 1 to {MAX_CHOICES} distinct single-line choices of at most 128 bytes each")]
    Choices,
    /// The picker has too many rows.
    #[error("Expected at most {MAX_ITEMS} choices")]
    ItemLimit,
    /// The only valid answer would be a missing row.
    #[error("A single-choice picker needs at least one item")]
    Empty,
    /// Two rows use the same trimmed ID.
    #[error("Duplicate choice ID")]
    Duplicate,
    /// A picker icon is unavailable.
    #[error("Unknown picker icon")]
    Icon,
    /// Multiple selection must use known IDs.
    #[error("Cannot combine multiple and allow_other")]
    Other,
    /// The picker does not accept initial selections.
    #[error("Selected items require multiple")]
    Preselected,
}

/// Tag for a question sent to a registered desktop.
pub const CLIENT_PROMPT: u8 = b'Q';
/// Request the current answer without blocking desktop control.
pub const PROMPT_POLL: u8 = b'?';
/// Close a pending question when the caller leaves or another desktop answers.
pub const PROMPT_DISMISS: u8 = b'D';

#[cfg(test)]
mod tests;
