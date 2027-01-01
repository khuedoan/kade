//! A window filters its tab and activity lists together. A filter never changes
//! the host order, the active terminal or the set of notification sources.

use kade_config::ActivityGroup;
use kade_protocol::terminal::Activity;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice<H> {
    All,
    Online,
    Only(H),
    Toggle(H),
    Idle,
    Group(ActivityGroup),
}

enum Membership<H> {
    All,
    Selected(Vec<H>),
}

pub(crate) struct Filters<H> {
    members: Membership<H>,
    online_only: bool,
    show_idle: bool,
    group: ActivityGroup,
}

impl<H: Copy + Eq> Filters<H> {
    pub(crate) const fn new(group: ActivityGroup) -> Self {
        Self {
            members: Membership::All,
            online_only: false,
            show_idle: true,
            group,
        }
    }

    pub(crate) fn includes(&self, host: H, online: bool) -> bool {
        self.selected(host) && (!self.online_only || online)
    }

    fn selected(&self, host: H) -> bool {
        match &self.members {
            Membership::All => true,
            Membership::Selected(ids) => ids.contains(&host),
        }
    }

    pub(super) const fn filters_hosts(&self) -> bool {
        self.online_only || !matches!(self.members, Membership::All)
    }

    pub(super) const fn filters_activity(&self) -> bool {
        self.filters_hosts() || !self.show_idle
    }

    pub(crate) const fn group(&self) -> ActivityGroup {
        self.group
    }

    pub(super) const fn shows(&self, activity: Activity) -> bool {
        match activity {
            Activity::Idle => self.show_idle,
            Activity::Blocked | Activity::Error | Activity::Working | Activity::Done => true,
        }
    }

    pub(crate) fn checked(&self, choice: Choice<H>) -> bool {
        match choice {
            Choice::All => !self.filters_hosts(),
            Choice::Online => self.online_only,
            Choice::Only(id) | Choice::Toggle(id) => self.selected(id),
            Choice::Idle => self.show_idle,
            Choice::Group(group) => self.group == group,
        }
    }

    pub(crate) fn apply(&mut self, choice: Choice<H>, hosts: &[H]) {
        if let Choice::Only(id) | Choice::Toggle(id) = choice
            && !hosts.contains(&id)
        {
            return;
        }

        match choice {
            Choice::All => {
                self.members = Membership::All;
                self.online_only = false;
            }
            Choice::Online => self.online_only = !self.online_only,
            Choice::Only(id) => {
                self.members = Membership::Selected(vec![id]);
                self.online_only = false;
            }
            Choice::Toggle(id) => self.toggle(id, hosts),
            Choice::Idle => self.show_idle = !self.show_idle,
            Choice::Group(group) => self.group = group,
        }
    }

    fn toggle(&mut self, id: H, hosts: &[H]) {
        let mut selected = match &self.members {
            Membership::All => hosts.to_vec(),
            Membership::Selected(ids) => ids.clone(),
        };

        if selected.contains(&id) {
            if selected.len() == 1 {
                return;
            }

            selected.retain(|host| *host != id);
        } else {
            selected.push(id);
        }

        self.members = if selected.len() == hosts.len() {
            Membership::All
        } else {
            Membership::Selected(selected)
        };
    }

    pub(crate) fn forget(&mut self, id: H) {
        if let Membership::Selected(ids) = &mut self.members {
            ids.retain(|host| *host != id);

            if ids.is_empty() {
                self.members = Membership::All;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Activity, ActivityGroup, Choice, Filters};

    #[test]
    fn online_tracks_the_connection_and_manual_selection_follows_host_order() {
        let mut filters = Filters::new(ActivityGroup::Priority);
        let hosts = &[7, 3, 9];
        assert!(filters.checked(Choice::All));
        assert!(filters.includes(9, false));

        filters.apply(Choice::Online, hosts);
        assert!(!filters.includes(9, false));
        assert!(filters.includes(9, true));

        filters.apply(Choice::Only(7), hosts);
        filters.apply(Choice::Toggle(3), hosts);
        let visible = |filter: &Filters<_>| {
            hosts
                .iter()
                .copied()
                .filter(|&id| filter.includes(id, false))
                .collect::<Vec<_>>()
        };
        assert_eq!(visible(&filters), [7, 3]);

        filters.apply(Choice::Toggle(9), hosts);
        assert!(filters.checked(Choice::All));
    }

    #[test]
    fn toggling_membership_never_reveals_unrelated_offline_hosts() {
        let mut filters = Filters::new(ActivityGroup::Priority);
        let hosts = &[7, 3, 9];
        filters.apply(Choice::Online, hosts);
        assert!(!filters.checked(Choice::All));
        assert!(filters.checked(Choice::Only(9)));
        assert!(!filters.includes(9, false));

        filters.apply(Choice::Toggle(3), hosts);
        assert!(filters.checked(Choice::Online));
        assert!(filters.includes(7, true));
        assert!(!filters.includes(3, true));
        assert!(!filters.includes(9, false));
        assert!(filters.includes(9, true));

        filters.apply(Choice::Toggle(3), hosts);
        assert!(filters.checked(Choice::Online));
        assert!(!filters.checked(Choice::All));
        assert!(!filters.includes(9, false));
    }

    #[test]
    fn online_preserves_membership_until_all_hosts_clears_both_filters() {
        let mut filters = Filters::new(ActivityGroup::Session);
        let hosts = &[7, 3, 9];
        filters.apply(Choice::Idle, hosts);
        filters.apply(Choice::Only(3), hosts);

        filters.apply(Choice::Online, hosts);
        assert!(!filters.includes(3, false));
        assert!(filters.includes(3, true));
        assert!(!filters.includes(7, true));

        filters.apply(Choice::Online, hosts);
        assert!(filters.includes(3, false));
        assert!(!filters.includes(7, true));

        filters.apply(Choice::Online, hosts);
        filters.apply(Choice::All, hosts);
        assert!(filters.checked(Choice::All));
        assert!(!filters.checked(Choice::Online));
        assert!(hosts.iter().all(|&host| filters.includes(host, false)));
        assert!(!filters.shows(Activity::Idle));
        assert_eq!(filters.group(), ActivityGroup::Session);
    }

    #[test]
    fn a_stale_menu_and_closing_the_last_selected_host_cannot_hide_every_row() {
        let mut filters = Filters::new(ActivityGroup::Session);
        let hosts = &[1, 2];

        filters.apply(Choice::Only(1), hosts);
        for choice in [Choice::Only(9), Choice::Toggle(9), Choice::Toggle(1)] {
            filters.apply(choice, hosts);
            assert!(filters.includes(1, false));
            assert!(!filters.includes(2, true));
        }

        filters.forget(1);
        assert!(filters.includes(2, false));
        assert!(filters.checked(Choice::All));
    }

    #[test]
    fn hiding_idle_programs_preserves_the_group_and_active_reports() {
        let mut filters = Filters::new(ActivityGroup::Session);
        let hosts = &[1];

        assert!(filters.shows(Activity::Idle));
        assert!(!filters.filters_activity());

        filters.apply(Choice::Idle, hosts);
        assert!(filters.filters_activity());
        assert!(!filters.filters_hosts());
        assert!(!filters.shows(Activity::Idle));
        assert!(filters.shows(Activity::Working));
        assert_eq!(filters.group(), ActivityGroup::Session);

        filters.apply(Choice::Group(ActivityGroup::Priority), hosts);
        assert!(!filters.checked(Choice::Idle));
        assert_eq!(filters.group(), ActivityGroup::Priority);
    }
}
