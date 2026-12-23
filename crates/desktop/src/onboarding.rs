//! Guided setup shares the palette and dispatches the same actions as the workspace.

mod setup;
use self::setup::{Integration, Review};
pub(crate) use self::setup::{Outcome, Setup};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Topic {
    Home,
    Workspace,
    Appearance,
    Machines,
}

pub(crate) enum Guide {
    Topic(Topic),
    Review(Review),
    Loading,
}

impl Guide {
    pub(crate) fn placeholder(&self) -> &'static str {
        match self {
            Self::Topic(Topic::Home) => "Getting started…",
            Self::Topic(Topic::Workspace) => "Sessions, tabs and panes…",
            Self::Topic(Topic::Appearance) => "Appearance…",
            Self::Topic(Topic::Machines) => "Machines…",
            Self::Review(review) => review.placeholder(),
            Self::Loading => "Setting up this computer…",
        }
    }
}
