//! Report selector failures without printing request or host error text.

use kade_client::Error as ClientError;
use kade_protocol::api::error::TerminalLookupFailure;
use kade_protocol::names::LookupError;
use std::error::Error;
use std::fmt::{self, Display, Formatter};

#[derive(Clone, Copy, Debug, strum::Display)]
#[strum(serialize_all = "lowercase")]
pub(super) enum Kind {
    Session,
    Window,
    Pane,
    Block,
}

#[derive(Debug)]
enum Failure {
    Missing,
    OutsideSelection,
    Ambiguous(Option<[String; 2]>),
}

#[derive(Debug)]
pub(crate) struct TargetError {
    kind: Kind,
    selector: String,
    failure: Failure,
}

impl TargetError {
    pub(crate) const EXIT_STATUS: i32 = 3;

    fn new(kind: Kind, reference: &str, failure: Failure) -> Self {
        let selector = if reference.len() <= 64 {
            format!("{reference:?}")
        } else {
            "<selector exceeds 64 bytes>".to_owned()
        };
        Self {
            kind,
            selector,
            failure,
        }
    }

    pub(super) fn missing(kind: Kind, reference: &str) -> Self {
        Self::new(kind, reference, Failure::Missing)
    }

    pub(super) fn outside_selection(reference: &str) -> Self {
        Self::new(Kind::Window, reference, Failure::OutsideSelection)
    }

    pub(super) fn from_lookup<Id: Display>(
        kind: Kind,
        reference: &str,
        error: LookupError<Id>,
    ) -> Self {
        match error {
            LookupError::Unknown(_) => Self::missing(kind, reference),
            LookupError::Ambiguous(_, first, second) => Self::new(
                kind,
                reference,
                Failure::Ambiguous(Some([first.to_string(), second.to_string()])),
            ),
        }
    }

    pub(in crate::cli) fn from_terminal_rejection(
        reference: &str,
        error: ClientError,
    ) -> anyhow::Error {
        if let ClientError::Rejected(rejection) = &error {
            match TerminalLookupFailure::from_code(rejection.code) {
                Some(TerminalLookupFailure::Missing) => {
                    return Self::missing(Kind::Block, reference).into();
                }
                Some(TerminalLookupFailure::Ambiguous) => {
                    return Self::new(Kind::Block, reference, Failure::Ambiguous(None)).into();
                }
                None => (),
            }
        }
        error.into()
    }
}

impl Display for TargetError {
    fn fmt(&self, output: &mut Formatter<'_>) -> fmt::Result {
        write!(output, "{} target {}", self.kind, self.selector)?;
        match &self.failure {
            Failure::Missing => output.write_str(" not found"),
            Failure::OutsideSelection => output.write_str(
                " is outside the selected sessions. Use `kade window session` to change sessions.",
            ),
            Failure::Ambiguous(Some([first, second])) => {
                write!(
                    output,
                    " is ambiguous. Use a full ID such as {first} or {second}."
                )
            }
            Failure::Ambiguous(None) => {
                output.write_str(" is ambiguous. Use a full block ID or a unique terminal name.")
            }
        }
    }
}

impl Error for TargetError {}
