//! Decide which host and session rows are visible before building any UI.

use crate::tabs::list::ListedTab;
use kade_protocol::SessionId;
use kade_protocol::api::session::SessionView;
use std::borrow::Cow;
use std::collections::BTreeSet;

type Tabs<'catalog> = Vec<ListedTab<'catalog>>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Disclosure {
    Expanded,
    Collapsed,
}

#[derive(Clone, Copy)]
pub(super) enum Mode<'filter> {
    Browse {
        host: Disclosure,
        collapsed: &'filter BTreeSet<SessionId>,
    },
    Search(&'filter str),
}

#[derive(Clone, Copy)]
pub(super) enum Order {
    Catalog,
    Scoped(SessionId),
}

#[derive(PartialEq)]
pub(super) enum Heading<'session> {
    Named(Cow<'session, SessionView>, Option<Disclosure>),
    Unassigned,
}

type Section<'a> = (Option<Heading<'a>>, Tabs<'a>);

struct Group<'catalog> {
    id: Option<SessionId>,
    tabs: Tabs<'catalog>,
}
