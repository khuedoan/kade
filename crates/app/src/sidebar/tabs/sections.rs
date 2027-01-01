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

#[cfg(test)]
mod tests {
    use super::*;

    use crate::session::{test_session, test_tab};
    use Heading::{Named, Unassigned};

    fn catalog() -> [SessionView; 3] {
        [("a", "Atlas"), ("b", "Build"), ("c", "Client")].map(|(id, name)| SessionView {
            id: test_session(id),
            name: name.into(),
        })
    }

    fn tab(name: &'static str, session: Option<&'static str>) -> ListedTab<'static> {
        ListedTab {
            name,
            label: name,
            program: None,
            directory: None,
            session: session.map(test_session),
            target: test_tab(name),
            index: None,
            hosted: None,
        }
    }

    fn visible<'a>(
        mode: Mode<'a>,
        catalog: &'a [SessionView],
        order: Order,
        tabs: Tabs<'a>,
    ) -> Vec<Section<'a>> {
        mode.sections("Mac", catalog, order, || tabs)
            .expect("the host should be visible")
            .collect()
    }

    #[test]
    fn single_session_keeps_its_name_when_expanded_or_collapsed() {
        let catalog = catalog();
        for collapsed in [BTreeSet::new(), BTreeSet::from([test_session("a")])] {
            let sections = visible(
                Mode::new("", false, &collapsed),
                &catalog[..1],
                Order::Catalog,
                vec![tab("Main", Some("a"))],
            );
            assert!(
                matches!(&sections[0].0, Some(Named(session, Some(_))) if session.name == "Atlas")
            );
            assert_eq!(sections[0].1.is_empty(), !collapsed.is_empty());
        }
    }

    #[test]
    fn local_sessions_follow_the_catalog_and_keep_unassigned_tabs_together() {
        let catalog = catalog();
        let closed = BTreeSet::new();
        let tabs = vec![
            tab("Editor", Some("b")),
            tab("Terminal", Some("a")),
            tab("Logs", None),
            tab("History", Some("b")),
        ];

        let sections = visible(
            Mode::new("", false, &closed),
            &catalog,
            Order::Catalog,
            tabs,
        );

        let [
            (Some(Named(Cow::Borrowed(a), Some(Disclosure::Expanded))), first),
            (Some(Named(Cow::Borrowed(b), Some(Disclosure::Expanded))), second),
            (Some(Named(Cow::Borrowed(c), Some(Disclosure::Expanded))), empty),
            (Some(Unassigned), other),
        ] = sections.as_slice()
        else {
            panic!("expected three local sessions and the unassigned group")
        };

        assert_eq!([*a, *b, *c], catalog.each_ref());
        assert_eq!(first[0].name, "Terminal");
        assert_eq!(
            second.iter().map(|tab| tab.name).collect::<Vec<_>>(),
            ["Editor", "History"]
        );
        assert!(empty.is_empty());
        assert_eq!(other[0].name, "Logs");
    }

    #[test]
    fn remote_order_follows_the_first_matching_tab() {
        let catalog = catalog();
        let closed = BTreeSet::new();
        let tabs = vec![
            tab("Editor", Some("a")),
            ListedTab {
                directory: Some("~/Projects"),
                ..tab("Terminal", Some("b"))
            },
            ListedTab {
                directory: Some("~/Projects"),
                ..tab("History", Some("a"))
            },
        ];

        let sections = visible(
            Mode::new("mac projects", false, &closed),
            &catalog,
            Order::Catalog,
            tabs,
        );

        let [
            (Some(Named(Cow::Borrowed(first), None)), a),
            (Some(Named(Cow::Borrowed(second), None)), b),
        ] = sections.as_slice()
        else {
            panic!("only matching sessions should be visible")
        };

        assert_eq!([*first, *second], [&catalog[0], &catalog[1]]);
        assert_eq!(b[0].name, "Terminal");
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "History");
    }

    #[test]
    fn a_stale_collapse_cannot_hide_tabs_without_a_title() {
        let closed = BTreeSet::from([test_session("missing")]);
        let tabs = vec![
            tab("Shell", Some("missing")),
            tab("Logs", None),
            tab("Git", Some("missing")),
        ];

        let sections = visible(Mode::new("", false, &closed), &[], Order::Catalog, tabs);
        let [(None, missing), (None, unassigned)] = sections.as_slice() else {
            panic!("missing session IDs must stay separate from unassigned tabs")
        };

        assert_eq!(
            missing.iter().map(|tab| tab.name).collect::<Vec<_>>(),
            ["Shell", "Git"]
        );
        assert_eq!(unassigned[0].name, "Logs");
    }

    #[test]
    fn clearing_search_restores_host_and_session_collapse() {
        let catalog = catalog();
        let closed = BTreeSet::from([test_session("b")]);
        let order = Order::Scoped(test_session("b"));
        let tabs = || {
            vec![ListedTab {
                label: "nvim",
                ..tab("Editor", Some("b"))
            }]
        };

        let search = Mode::new("build nvim", true, &closed);
        assert!(search.disclosure().is_none());
        let found = visible(search, &catalog, order, tabs());
        assert!(
            matches!(found.as_slice(), [(Some(Named(Cow::Borrowed(entry), None)), tabs)] if entry.id == test_session("b") && tabs.len() == 1)
        );

        let cleared = Mode::new("", true, &closed);
        assert!(matches!(cleared.disclosure(), Some(Disclosure::Collapsed)));
        let groups = cleared.sections("Mac", &catalog, order, || {
            panic!("a closed host must not list its tabs")
        });
        assert_eq!(groups.unwrap().count(), 0);

        let expanded = Mode::new("", false, &closed);
        let restored = visible(expanded, &catalog, order, tabs());
        assert!(
            matches!(restored.as_slice(), [(Some(Named(entry, Some(Disclosure::Collapsed))), tabs)] if entry.id == test_session("b") && tabs.is_empty())
        );
    }

    #[test]
    fn host_and_session_matches_preserve_empty_headings_and_scope() {
        let catalog = catalog();
        let closed = BTreeSet::new();
        let search = |query| Mode::new(query, false, &closed);

        let all = visible(search("mac"), &catalog, Order::Catalog, Vec::new());
        assert_eq!(all.len(), catalog.len());

        let empty = visible(search("mac client"), &catalog, Order::Catalog, Vec::new());
        assert!(
            matches!(empty.as_slice(), [(Some(Named(Cow::Borrowed(entry), None)), tabs)] if entry.id == test_session("c") && tabs.is_empty())
        );

        let scoped = visible(
            search("mac"),
            &catalog,
            Order::Scoped(test_session("b")),
            Vec::new(),
        );
        assert!(
            matches!(scoped.as_slice(), [(Some(Named(Cow::Borrowed(entry), None)), _)] if entry.id == test_session("b"))
        );

        assert!(
            search("client")
                .sections("Mac", &catalog, Order::Scoped(test_session("b")), Vec::new)
                .is_none()
        );
    }
}
