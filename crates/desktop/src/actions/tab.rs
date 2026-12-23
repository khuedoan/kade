//! Keep tab menu choices, shortcuts and dispatch on the same state transitions.

use kade_config::commands::Builtin;
use std::cmp::Ordering;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OtherTabs {
    All,
    Left,
    Right,
}

impl OtherTabs {
    pub(crate) const fn includes(self, relative_to_active: Ordering) -> bool {
        match relative_to_active {
            Ordering::Equal => false,
            Ordering::Less => matches!(self, Self::All | Self::Left),
            Ordering::Greater => matches!(self, Self::All | Self::Right),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabMark {
    Mute,
    Unmute,
    Read,
    Unread,
}

impl TabMark {
    pub(crate) const fn builtin(self) -> Builtin {
        match self {
            Self::Mute => Builtin::MuteTab,
            Self::Unmute => Builtin::UnmuteTab,
            Self::Read => Builtin::MarkTabRead,
            Self::Unread => Builtin::MarkTabUnread,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::OtherTabs;

    #[test]
    fn close_commands_never_include_the_active_tab() {
        for (side, expected) in [
            (OtherTabs::All, vec![0, 1, 3, 4]),
            (OtherTabs::Left, vec![0, 1]),
            (OtherTabs::Right, vec![3, 4]),
        ] {
            let indices = (0..5).filter(|index| side.includes(index.cmp(&2)));
            assert_eq!(indices.collect::<Vec<_>>(), expected, "{side:?}");
        }
    }
}
