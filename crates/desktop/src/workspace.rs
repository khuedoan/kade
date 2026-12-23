pub(crate) mod grid;
mod tab_edits;
pub(crate) use self::tab_edits::TabEdit;
use self::tab_edits::TabEdits;
use crate::actions::TabMark;
use crate::resume::{HostViews, TabMarks, ViewPreferences};
impl TabMark {
    pub(crate) const fn choices(tab: TabMarks) -> [Self; 2] {
        [
            if tab.muted { Self::Unmute } else { Self::Mute },
            if tab.unread { Self::Read } else { Self::Unread },
        ]
    }

    pub(crate) const fn apply(self, tab: &mut TabMarks) {
        match self {
            Self::Mute => tab.muted = true,
            Self::Unmute => tab.muted = false,
            Self::Read => tab.unread = false,
            Self::Unread => tab.unread = true,
        }
    }
}

#[test]
fn menu_and_shortcuts_change_only_the_selected_tab_property() {
    for muted in [false, true] {
        for unread in [false, true] {
            let mut tab = TabMarks { muted, unread };
            let [muting, read_state] = TabMark::choices(tab);

            assert_ne!(muting.builtin(), read_state.builtin());

            muting.apply(&mut tab);
            assert_eq!(tab.muted, !muted);
            assert_eq!(tab.unread, unread);
            assert!(!TabMark::choices(tab).contains(&muting));

            read_state.apply(&mut tab);
            assert_eq!(tab.muted, !muted);
            assert_eq!(tab.unread, !unread);
            assert!(!TabMark::choices(tab).contains(&read_state));
        }
    }
}
