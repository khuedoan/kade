//! Stable session identities and names shared by local and hosted workspaces.

use crate::{SessionId, names};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Maximum session count, including groups reserved for Undo.
pub const MAX_HOSTED_SESSIONS: usize = 256;

/// The exact owner of a window or resource, including the ungrouped workspace.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Deserialize, Serialize)]
#[serde(untagged)]
pub enum SessionScope {
    /// Resources outside every named session.
    Ungrouped,
    /// Only the resources of this session.
    Named(SessionId),
}

impl From<Option<SessionId>> for SessionScope {
    fn from(id: Option<SessionId>) -> Self {
        id.map_or(Self::Ungrouped, Self::Named)
    }
}

impl SessionScope {
    /// The identifier used for membership in saved layouts and protocol records.
    #[must_use]
    pub const fn id(self) -> Option<SessionId> {
        match self {
            Self::Named(id) => Some(id),
            Self::Ungrouped => None,
        }
    }
}

/// A named group of tabs. Commands can refer to this group by ID or name.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SessionView {
    /// Stable key used by tabs when the session is renamed.
    pub id: SessionId,
    /// Names may repeat. Use the ID for an exact match.
    pub name: String,
}

impl SessionView {
    /// Keep the 32-digit hexadecimal namespace for stable IDs, including deleted IDs.
    #[must_use]
    pub fn valid_name(name: &str) -> bool {
        names::valid_tab_name(name)
            && !(name.len() == 32 && name.bytes().all(|byte| byte.is_ascii_hexdigit()))
    }

    /// Choose an unused adjective and noun. Include names reserved for Undo.
    #[must_use]
    pub fn generated_name<'a>(
        id: SessionId,
        sessions: impl IntoIterator<Item = &'a Self>,
    ) -> Option<String> {
        const ADJECTIVES: [&str; 16] = [
            "amber", "autumn", "bright", "clear", "cloudy", "cool", "golden", "green", "hidden",
            "misty", "quiet", "silver", "still", "sunny", "warm", "wild",
        ];
        const NOUNS: [&str; 16] = [
            "bay", "brook", "cliff", "cove", "dune", "field", "forest", "grove", "harbor", "hill",
            "lake", "meadow", "peak", "ridge", "river", "vale",
        ];

        let used: BTreeSet<_> = sessions
            .into_iter()
            .map(|s| s.name.to_lowercase())
            .collect();
        let start = usize::from(id.0.get().to_le_bytes()[0]);
        (0..ADJECTIVES.len() * NOUNS.len())
            .map(|offset| {
                let pair = start + offset;
                let adjective = ADJECTIVES[pair % ADJECTIVES.len()];
                let noun = NOUNS[(pair / ADJECTIVES.len()) % NOUNS.len()];
                format!("{adjective}-{noun}")
            })
            .find(|name| !used.contains(name))
    }

    /// Resolve one session label, ID or unique ID suffix.
    ///
    /// # Errors
    /// Report a missing session or the first two matching IDs.
    pub fn resolve<'a>(
        sessions: impl IntoIterator<Item = &'a Self>,
        reference: &str,
    ) -> Result<SessionId, names::LookupError<SessionId>> {
        names::resolve_id(
            "session",
            reference,
            sessions.into_iter().map(|session| names::Candidate {
                id: session.id,
                handle: None,
                label: Some(&session.name),
            }),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repeated_labels_require_an_id() {
        let [a, b] = ["a", "b"].map(|letter| SessionView {
            id: letter.repeat(32).parse().unwrap(),
            name: "Café".into(),
        });
        assert_eq!(SessionView::resolve([&a], "CAFÉ"), Ok(a.id));
        assert_eq!(
            SessionView::resolve([&a, &b], "CAFÉ"),
            Err(names::LookupError::Ambiguous("session", a.id, b.id))
        );
        assert_eq!(SessionView::resolve([&a, &b], &b.id.to_string()), Ok(b.id));
    }

    #[test]
    fn an_exact_name_takes_priority_over_an_ambiguous_suffix() {
        let [a, b] = ["0011", "1011"].map(|tail| SessionView {
            id: format!("{}{}", "a".repeat(28), tail).parse().unwrap(),
            name: "Build".into(),
        });
        let mut c = b.clone();
        c.name = "11".into();

        assert_eq!(SessionView::resolve([&a, &b], "0011"), Ok(a.id));
        assert_eq!(
            SessionView::resolve([&a, &b], "11"),
            Err(names::LookupError::Ambiguous("session", a.id, b.id))
        );
        assert_eq!(SessionView::resolve([&a, &c], "11"), Ok(c.id));
    }

    #[test]
    fn generated_names_skip_reserved_names_in_any_case() {
        let id = "a".repeat(32).parse().unwrap();
        let first = SessionView::generated_name(id, []).unwrap();
        let reserved = SessionView {
            id,
            name: first.to_uppercase(),
        };
        let next = SessionView::generated_name(id, [&reserved]).unwrap();
        assert_ne!(next, first);
    }
}
