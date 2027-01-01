//! Terminal and file preview surfaces.

pub(crate) mod preview;
pub(crate) mod terminal;

use self::preview::FilePane;
use self::terminal::pane::Pane;

#[derive(Clone, Copy)]
pub(crate) enum Block<'a> {
    Terminal(&'a Pane, &'a str),
    File(&'a FilePane),
}

impl<'a> Block<'a> {
    pub(crate) fn label(self) -> &'a str {
        match self {
            Self::Terminal(_, label) => label,
            Self::File(file) => file.label(),
        }
    }
}
