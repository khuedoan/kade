//! Decide which host and session rows are visible before building any UI.

use crate::actions;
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

impl Group<'_> {
    const fn empty(id: SessionId) -> Self {
        Self {
            id: Some(id),
            tabs: Vec::new(),
        }
    }
}

impl<'filter> Mode<'filter> {
    pub(super) const fn new(
        query: &'filter str,
        host_collapsed: bool,
        collapsed: &'filter BTreeSet<SessionId>,
    ) -> Self {
        if !query.is_empty() {
            return Self::Search(query);
        }

        let host = if host_collapsed {
            Disclosure::Collapsed
        } else {
            Disclosure::Expanded
        };

        Self::Browse { host, collapsed }
    }

    pub(super) const fn disclosure(self) -> Option<Disclosure> {
        match self {
            Self::Browse { host, .. } => Some(host),
            Self::Search(_) => None,
        }
    }

    pub(super) fn sections<L: FnOnce() -> Tabs<'filter>>(
        self,
        host: &str,
        catalog: &'filter [SessionView],
        order: Order,
        listed: L,
    ) -> Option<impl Iterator<Item = Section<'filter>> + use<'filter, L>> {
        let groups = match self {
            Self::Browse {
                host: Disclosure::Collapsed,
                ..
            } => Vec::new(),
            Self::Browse {
                host: Disclosure::Expanded,
                ..
            } => matching(host, "", catalog, order, listed())?,
            Self::Search(query) => matching(host, query, catalog, order, listed())?,
        };

        Some(groups.into_iter().map(move |Group { id, mut tabs }| {
            let heading = match id {
                None if matches!(order, Order::Catalog) && !catalog.is_empty() => {
                    Some(Heading::Unassigned)
                }
                None => None,
                Some(id) => catalog
                    .iter()
                    .find(|session| session.id == id)
                    .map(|session| {
                        let disclosure = match self {
                            Self::Search(_) => None,
                            Self::Browse { collapsed, .. } if collapsed.contains(&id) => {
                                tabs.clear();
                                Some(Disclosure::Collapsed)
                            }
                            Self::Browse { .. } => Some(Disclosure::Expanded),
                        };
                        Heading::Named(Cow::Borrowed(session), disclosure)
                    }),
            };
            (heading, tabs)
        }))
    }
}

fn matching<'a>(
    host: &str,
    query: &str,
    catalog: &'a [SessionView],
    order: Order,
    tabs: Tabs<'a>,
) -> Option<Vec<Group<'a>>> {
    let title = |id: SessionId| {
        catalog
            .iter()
            .find(|entry| entry.id == id)
            .map(|entry| entry.name.as_str())
    };
    let host_matches = actions::matches_query(query, [host]);

    let mut groups: Vec<_> = match order {
        Order::Catalog => catalog.iter().map(|entry| Group::empty(entry.id)).collect(),
        Order::Scoped(id) => vec![Group::empty(id)],
    };

    for tab in tabs {
        if !host_matches
            && !actions::matches_query(
                query,
                [
                    host,
                    tab.label,
                    tab.name,
                    tab.directory.unwrap_or_default(),
                    tab.session.and_then(title).unwrap_or_default(),
                ],
            )
        {
            continue;
        }

        let id = tab.session;
        if let Some(group) = groups.iter_mut().find(|group| group.id == id) {
            group.tabs.push(tab);
        } else {
            groups.push(Group {
                id,
                tabs: vec![tab],
            });
        }
    }

    if !host_matches {
        groups.retain(|group| {
            !group.tabs.is_empty()
                || group
                    .id
                    .and_then(title)
                    .is_some_and(|name| actions::matches_query(query, [host, name]))
        });

        if groups.is_empty() {
            return None;
        }
    }

    Some(groups)
}
