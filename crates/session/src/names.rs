//! Display labels, automatic numbering and tab identifiers.

use std::fmt::Display;
use std::str::FromStr;

/// A command may address a resource by ID, exact handle, or display label.
pub struct Candidate<'a, Id> {
    /// Stable identity on this host.
    pub id: Id,
    /// Case-sensitive terminal handle. A session or window has no handle.
    pub handle: Option<&'a str>,
    /// Display labels may repeat.
    pub label: Option<&'a str>,
}

/// A selector must identify exactly one resource.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum LookupError<Id> {
    /// No matching resource.
    #[error("Unknown {0}")]
    Unknown(&'static str),
    /// A label or suffix identified multiple resources.
    #[error("Ambiguous {0}. Use a full ID such as {1} or {2}.")]
    Ambiguous(&'static str, Id, Id),
}

/// Full IDs never select a different resource by label. Prefer handles to labels
/// and labels to suffixes so a new ID cannot shadow a name.
///
/// # Errors
/// Return the first two distinct matching IDs if the best match is ambiguous.
pub fn resolve_id<'a, Id: Copy + Display + Eq + FromStr>(
    resource: &'static str,
    reference: &str,
    entries: impl IntoIterator<Item = Candidate<'a, Id>>,
) -> Result<Id, LookupError<Id>> {
    let mut entries = entries.into_iter();
    if let Ok(id) = reference.parse() {
        return entries
            .any(|row| row.id == id)
            .then_some(id)
            .ok_or(LookupError::Unknown(resource));
    }
    if reference.is_empty() {
        return Err(LookupError::Unknown(resource));
    }

    let label = reference.to_lowercase();
    let suffix = reference.bytes().all(|b| b.is_ascii_hexdigit());
    let mut result = Err(LookupError::Unknown(resource));
    let mut by_label = false;
    for entry in entries {
        if entry.handle == Some(reference) {
            return Ok(entry.id);
        }
        if entry.label.is_some_and(|name| name.to_lowercase() == label) {
            if !by_label {
                by_label = true;
                result = Ok(entry.id);
                continue;
            }
        } else if by_label || !suffix || !entry.id.to_string().ends_with(reference) {
            continue;
        }
        match result {
            Err(LookupError::Unknown(_)) => result = Ok(entry.id),
            Ok(id) if entry.id != id => {
                result = Err(LookupError::Ambiguous(resource, id, entry.id));
            }
            _ => {}
        }
    }
    result
}

/// Accept nonempty display names of at most 64 bytes without control characters.
#[must_use]
pub fn valid_host_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !name.chars().any(char::is_control)
}

/// Apply the host name rules and reject surrounding whitespace.
#[must_use]
pub fn valid_tab_name(name: &str) -> bool {
    name == name.trim() && valid_host_name(name)
}

/// An absent label restores the terminal title. Supplied labels use the tab name rules.
#[must_use]
pub fn valid_pane_label(label: Option<&str>) -> bool {
    label.is_none_or(valid_tab_name)
}

// Integer parsing accepts a leading plus sign or zero. Generated labels never use either.
fn label_number(digits: &str) -> Option<usize> {
    let [b'1'..=b'9', ..] = digits.as_bytes() else {
        return None;
    };
    digits.parse().ok()
}

fn next_numbered_name<'names>(
    label: &str,
    first: usize,
    names: impl Iterator<Item = &'names str>,
) -> String {
    let mut used: Vec<_> = names
        .filter_map(|name| {
            let (prefix, digits) = name.split_once(' ')?;
            if !prefix.eq_ignore_ascii_case(label) {
                return None;
            }
            label_number(digits)
        })
        .collect();
    used.sort_unstable();

    let mut next = first;
    for number in used {
        if number > next {
            break;
        }
        if number == next {
            next += 1;
        }
    }

    format!("{label} {next}")
}

/// Reuse the first free host number, ignoring ASCII case.
pub fn next_host_name<'names>(names: impl Iterator<Item = &'names str>) -> String {
    next_numbered_name("Host", 1, names)
}

/// Reserve the first position for the main tab. Include names held for Undo.
pub fn next_tab_name<'names>(names: impl Iterator<Item = &'names str>) -> String {
    next_numbered_name("Tab", 2, names)
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_canonical_numbers_reserve_an_automatic_name() {
        let hosts = [
            "HOST 1", "Host 01", "host 1", "Host +2", "Host 02", "Host 2 ",
        ];
        assert_eq!(super::next_host_name(hosts.into_iter()), "Host 2");

        let tabs = [
            "Tab 1", "tAb 2", "tab 2", "Tab +3", "Tab 03", "Tab  3", "Tab 4",
        ];
        assert_eq!(super::next_tab_name(tabs.into_iter()), "Tab 3");
    }

    #[test]
    fn only_an_absent_pane_label_resets_the_title() {
        assert!(super::valid_pane_label(None));
        assert!(super::valid_pane_label(Some(&"é".repeat(32))));
        for invalid in ["", " Work", "x\ny", &"é".repeat(33)] {
            assert!(!super::valid_pane_label(Some(invalid)), "{invalid:?}");
        }
    }

    #[test]
    fn tab_names_are_bounded_in_bytes() {
        let label = "é".repeat(32);
        assert!(super::valid_tab_name(&label));
        assert!(!super::valid_tab_name(&format!("{label}é")));
        assert!(!super::valid_tab_name(" Work "));
    }
}
