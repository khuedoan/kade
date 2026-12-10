//! A launch keeps the executable and its arguments in the same array on the wire.

use serde::{Deserialize, Serialize, Serializer};
use std::iter;

/// An executable and its literal arguments.
#[cfg_attr(
    feature = "schema",
    derive(schemars::JsonSchema),
    schemars(schema_with = "program_schema")
)]
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(try_from = "Vec<String>")]
pub struct Program {
    executable: String,
    arguments: Vec<String>,
}

/// A command line that cannot start a process.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ProgramError {
    /// The first item must name a program.
    #[error("{}", Self::MISSING_MESSAGE)]
    Missing,
    /// The operating system uses a NUL byte to end each argument.
    #[error("A program argument contains a NUL byte")]
    Nul,
}

impl ProgramError {
    pub(crate) const MISSING_MESSAGE: &str = "Missing program";
}

impl Program {
    /// Get the executable name or path.
    #[must_use]
    pub fn executable(&self) -> &str {
        &self.executable
    }

    /// Get the arguments after the executable.
    #[must_use]
    pub fn arguments(&self) -> &[String] {
        &self.arguments
    }
}

impl TryFrom<Vec<String>> for Program {
    type Error = ProgramError;

    fn try_from(argv: Vec<String>) -> Result<Self, Self::Error> {
        if argv.iter().any(|arg| arg.contains('\0')) {
            return Err(ProgramError::Nul);
        }
        let mut words = argv.into_iter();
        let executable = words
            .next()
            .filter(|name| !name.is_empty())
            .ok_or(ProgramError::Missing)?;
        Ok(Self {
            executable,
            arguments: words.collect(),
        })
    }
}

impl Serialize for Program {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(iter::once(&self.executable).chain(&self.arguments))
    }
}

#[cfg(feature = "schema")]
fn program_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    let pattern = r"^[^\u0000]*$";
    schemars::json_schema!({
        "type": "array",
        "minItems": 1,
        "prefixItems": [{"type": "string", "minLength": 1, "pattern": pattern}],
        "items": {"type": "string", "pattern": pattern}
    })
}
