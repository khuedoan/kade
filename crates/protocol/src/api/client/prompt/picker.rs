//! Searchable rows and the rules for an ordered selection.

use super::PromptError;
use super::field::{self, FieldRef};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Maximum number of rows in a searchable picker.
pub const MAX_ITEMS: usize = 2000;

/// Icon names accepted in a picker row on the wire.
pub const PICKER_ICONS: &[&str] = &[
    "branch", "clock", "code", "database", "document", "folder", "gear", "globe", "laptop", "link",
    "package", "person", "plus", "server", "star", "tag", "terminal",
];

/// One row in a searchable picker. Selection uses stable IDs even if the filter hides rows.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(untagged, deny_unknown_fields)]
pub enum Choice {
    /// A single string serves as both label and result.
    Plain(String),
    /// A row with optional display information.
    Item {
        /// Stable value to return to the script.
        id: String,
        /// Display label when it differs from the ID.
        title: Option<String>,
        /// Secondary label included in searches.
        subtitle: Option<String>,
        /// Additional searchable description.
        detail: Option<String>,
        /// Name of a built-in picker icon.
        icon: Option<String>,
        /// Initial check mark. Valid only with multiple selection.
        #[serde(default)]
        selected: bool,
    },
}

impl Choice {
    /// Value to return to the caller when this row is selected.
    #[must_use]
    pub fn id(&self) -> &str {
        match self {
            Self::Plain(id) | Self::Item { id, .. } => id,
        }
    }

    /// Display the supplied title, falling back to the ID.
    #[must_use]
    pub fn title(&self) -> &str {
        match self {
            Self::Item {
                title: Some(title), ..
            } => title,
            _ => self.id(),
        }
    }

    /// Whether to check this row when opening a multiple selection.
    #[must_use]
    pub const fn selected(&self) -> bool {
        matches!(self, Self::Item { selected: true, .. })
    }

    fn check_details(&self) -> Result<(), PromptError> {
        let Self::Item {
            title,
            subtitle,
            detail,
            icon,
            ..
        } = self
        else {
            return Ok(());
        };

        for label in [title, subtitle, detail].into_iter().flatten() {
            field::check_label(label)?;
        }
        if icon
            .as_deref()
            .is_some_and(|icon| !PICKER_ICONS.contains(&icon))
        {
            return Err(PromptError::Icon);
        }
        Ok(())
    }

    /// Fields searched by the command palette. A row without a title uses the ID.
    #[must_use]
    pub fn search_fields(&self) -> [&str; 4] {
        match self {
            Self::Plain(id) => [id, "", "", ""],
            Self::Item {
                id,
                title,
                subtitle,
                detail,
                ..
            } => [
                id,
                title.as_deref().unwrap_or_default(),
                subtitle.as_deref().unwrap_or_default(),
                detail.as_deref().unwrap_or_default(),
            ],
        }
    }
}

/// A searchable list with optional check marks or an alternative typed answer.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    /// Question shown above the input field.
    pub title: String,
    /// Rows in result order. Their IDs must be unique after trimming.
    pub items: Vec<Choice>,
    /// Return checked IDs in item order. An empty selection is valid.
    #[serde(default)]
    pub multiple: bool,
    /// Offer the typed filter as a separate answer for single selection.
    #[serde(default)]
    pub allow_other: bool,

    /// Hint shown when the field is empty.
    pub placeholder: Option<String>,
    /// Initial filter text. Filtering does not clear checked rows.
    pub value: Option<String>,
    /// Label of the submit button. Omit for the default action.
    pub confirm: Option<String>,
    /// Maximum response time in seconds, from 1 through 3,600. Omit for two minutes.
    pub timeout: Option<u32>,
}

impl Pick {
    /// Check the picker before use by a local action or a remote script.
    ///
    /// # Errors
    /// Reject invalid text, time limits, row counts, IDs, icons, or incompatible selection
    /// options.
    pub fn validate(&self) -> Result<(), PromptError> {
        FieldRef {
            title: &self.title,
            placeholder: self.placeholder.as_deref(),
            value: self.value.as_deref(),
            confirm: self.confirm.as_deref(),
            timeout: self.timeout,
        }
        .validate()?;

        if self.multiple && self.allow_other {
            return Err(PromptError::Other);
        }
        if !self.multiple && !self.allow_other && self.items.is_empty() {
            return Err(PromptError::Empty);
        }
        if self.items.len() > MAX_ITEMS {
            return Err(PromptError::ItemLimit);
        }

        let mut ids = HashSet::with_capacity(self.items.len());
        for item in &self.items {
            field::check_label(item.id())?;
            if !ids.insert(item.id().trim()) {
                return Err(PromptError::Duplicate);
            }
            if !self.multiple && item.selected() {
                return Err(PromptError::Preselected);
            }
            item.check_details()?;
        }
        Ok(())
    }

    /// Accept a multiple selection only in the original row order. Each match consumes the
    /// iterator through that row, so no ID can occur twice in a validated picker.
    #[must_use]
    pub fn accepts_selection(&self, ids: &[String]) -> bool {
        let mut choices = self.items.iter();
        self.multiple && ids.iter().all(|id| choices.any(|item| item.id() == id))
    }
}
