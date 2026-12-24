//! Preserve selection, duplicate labels and drag behavior while a list is on screen.

use crate::actions::{Command, Page, Palette, PaletteItems, PaneTarget};
use gpui::SharedString;
use std::collections::HashSet;

pub(super) struct Results {
    pub(super) entries: Vec<Entry>,
    pub(super) selected: Option<usize>,
    mode: Mode,
}

enum Mode {
    Browse,
    SearchCommands,
    Tabs { reorderable: bool },
}

pub(super) struct Entry {
    pub(super) command: Command,
    pub(super) label: SharedString,
    pub(super) hint: String,
    pub(super) duplicate: bool,
}

impl Results {
    pub(super) fn new(palette: &Palette, items: PaletteItems<'_>, selected: Option<usize>) -> Self {
        let filtering = !palette.query.is_empty();
        let mode = match &palette.page {
            Page::Commands(_) if filtering => Mode::SearchCommands,
            Page::Tabs { session, .. } => Mode::Tabs {
                reorderable: session.is_none()
                    && !filtering
                    && items
                        .iter()
                        .filter(|(command, ..)| command.is_tab())
                        .nth(1)
                        .is_some(),
            },
            _ => Mode::Browse,
        };

        let duplicates = duplicate_names(&items);
        let entries = items
            .into_iter()
            .map(|(command, label, hint)| Entry {
                command,
                label: label.to_owned().into(),
                hint: hint.to_owned(),
                duplicate: duplicates.contains(label),
            })
            .collect();

        Self {
            entries,
            selected,
            mode,
        }
    }

    pub(super) const fn accepts_drops(&self) -> bool {
        matches!(self.mode, Mode::Tabs { .. })
    }

    pub(super) const fn reorderable(&self) -> bool {
        matches!(self.mode, Mode::Tabs { reorderable: true })
    }

    pub(super) const fn search_kind(&self, command: &Command) -> Option<&'static str> {
        match self.mode {
            Mode::SearchCommands => command.search_kind(),
            Mode::Browse | Mode::Tabs { .. } => None,
        }
    }
}

fn duplicate_names<'a>(items: &[(Command, &'a str, &str)]) -> HashSet<&'a str> {
    let mut shown = HashSet::new();
    items
        .iter()
        .filter_map(|(command, label, _)| {
            let named = command.is_tab()
                || matches!(
                    command,
                    Command::FocusPane(PaneTarget::Attached(_) | PaneTarget::Host(_))
                        | Command::OpenSavedHost(_)
                        | Command::RemoveSavedHost(_)
                );

            (named && !shown.insert(*label)).then_some(*label)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{Command, Page, Palette, Results};

    use crate::session::{test_session, test_tab};

    #[test]
    fn filtered_and_scoped_lists_accept_drops_without_reordering_the_whole_tab_list() {
        let palette = |session| {
            Palette::new(Page::Tabs {
                other: Vec::new(),
                session,
            })
        };
        let mut all = palette(None);
        let tabs = vec![
            (Command::OpenTab(test_tab("first")), "First", ""),
            (Command::OpenTab(test_tab("second")), "Second", ""),
        ];
        let results = Results::new(&all, tabs.clone(), None);
        assert!(results.accepts_drops());
        assert!(results.reorderable());

        let one = Results::new(&all, tabs[..1].to_vec(), None);
        assert!(one.accepts_drops());
        assert!(!one.reorderable());

        all.insert_query_text("partial");
        let session = palette(Some(test_session("session")));
        for filtered in [all, session] {
            let results = Results::new(&filtered, tabs.clone(), None);
            assert!(results.accepts_drops());
            assert!(!results.reorderable());
        }
    }

    #[test]
    fn search_marks_both_duplicate_labels_and_keeps_the_command_identity() {
        let tab = |id: u32| Command::OpenTab(test_tab(&id.to_string()));
        let items = vec![
            (tab(1), "Build", ""),
            (tab(2), "Run", ""),
            (tab(3), "Build", ""),
        ];
        let mut palette = Palette::default();
        palette.insert_query_text("b");
        let results = Results::new(&palette, items, Some(2));

        assert_eq!(
            results
                .entries
                .iter()
                .map(|entry| entry.duplicate)
                .collect::<Vec<_>>(),
            [true, false, true]
        );
        let selected = &results.entries[results.selected.unwrap()];
        assert!(matches!(selected.command.local_tab(), Some(id) if *id == test_tab("3")));
        assert_eq!(results.search_kind(&selected.command), Some("Tab"));
        assert!(!results.accepts_drops());
        assert!(!results.reorderable());
    }
}
