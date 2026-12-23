//! Let the bundled CLI plan changes for this account. Review the plan again if paths change.

use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Integration {
    Agents,
    Terminal,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Review {
    integration: Integration,
    paths: Arc<[String]>,
    codex: bool,
}

impl Review {
    pub(super) fn placeholder(&self) -> &'static str {
        if self.paths.is_empty() {
            return "Already set up on this computer";
        }
        "Files to change on this computer…"
    }
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum Setup {
    Preview(Integration),
    Install(Review),
}

pub(crate) enum Outcome {
    Review(Review),
    Installed(&'static str),
}
