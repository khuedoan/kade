use crate::actions::{Command, Page, Palette};
use crate::hosts::{HostDeck, HostViewId, Machines};
use crate::window;
use crate::window::Desktop;
use crate::workspace::WorkspaceView;
use gpui::{Context, Window};
use kade_client::PaneId;
use kade_config::commands::Builtin;
use kade_protocol::ProcessRef;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PaneFocus {
    id: PaneId,
    scoped: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Location {
    host: HostViewId,
    pane: PaneFocus,
}

impl Location {
    fn matches(self, host: HostViewId, pane: PaneId) -> bool {
        self.host == host && self.pane.id == pane
    }
}

#[derive(Default)]
pub(crate) struct FocusHistory {
    entries: Vec<Location>,
    index: usize,
}

impl FocusHistory {
    fn remember(&mut self, location: Location) {
        if let Some(current) = self.entries.get_mut(self.index)
            && current.matches(location.host, location.pane.id)
        {
            *current = location;
            return;
        }

        self.entries.truncate(self.index + 1);
        if self.entries.len() == 64 {
            self.entries.remove(0);
        }

        self.entries.push(location);
        self.index = self.entries.len() - 1;
    }

    fn adjacent(&self, from: usize, step: isize) -> Option<(usize, Location)> {
        let index = from.checked_add_signed(step)?;
        Some((index, *self.entries.get(index)?))
    }
}

impl Desktop {
    pub(crate) fn focus_after_exit(&mut self, cx: &mut Context<Self>) {
        if self.settings.config.workspace.focus_previous_on_exit
            && let Some(hosts) = self.machines.host_state(cx)
        {
            let history = &hosts.focus_history;
            if let Some(entries) = history.entries.get(..=history.index)
                && let Some(pane) = self
                    .workspace
                    .last_in_scope(entries, HostViewId::current(cx))
            {
                self.focus_attached_pane(pane, cx);
                return;
            }
        }

        if !self.workspace.last_local_tab_closed() {
            return;
        }

        match self.settings.config.workspace.last_tab_action {
            kade_config::LastTabAction::KeepEmpty => {}
            kade_config::LastTabAction::NewTerminal => {
                if !self.workspace.view().native_io() || self.client_control.owns_host_events() {
                    self.replace_empty_tab(cx);
                }
            }
            kade_config::LastTabAction::Close => {
                let Some(window) = self.machines.host_window(cx) else {
                    return;
                };

                let host = cx.weak_entity();
                HostDeck::defer(window, cx, move |_, w, cx| {
                    window::update_if_alive(&host, cx, |app, cx| {
                        if app
                            .machines
                            .host_view(HostViewId::current(cx), cx)
                            .is_none()
                            || !app.workspace.last_local_tab_closed()
                        {
                            return;
                        }

                        if app.machines.multiple_hosts(cx) {
                            app.machines
                                .disconnect_host(&mut app.workspace, &mut app.input, w, cx);
                        } else {
                            w.remove_window();
                        }
                    });
                });
            }
        }
    }

    pub(crate) fn focus_host_pane(&mut self, address: ProcessRef, cx: &Context<Self>) {
        if self.workspace.catalog.process_name(address).is_none() {
            return;
        }
        let Some(entry) = self.workspace.catalog.owner(address.block).cloned() else {
            return;
        };
        self.workspace
            .follow_tab_scope(&mut self.input, entry.session);
        self.open_shared_tab(entry, Some(address.block), cx);
        self.workspace.save();
    }

    pub(crate) fn last_tab(&mut self, cx: &Context<Self>) {
        let Some(hosts) = self.machines.host_state(cx) else {
            return;
        };
        let history = &hosts.focus_history;
        let target = history.entries[..history.index]
            .iter()
            .rev()
            .filter(|location| location.host == HostViewId::current(cx))
            .filter_map(|location| {
                self.workspace
                    .tabs
                    .containing(self.workspace.file_panes.anchor(location.pane.id))
            })
            .find(|&index| {
                index != self.workspace.tabs.active()
                    && self.workspace.tab_in_scope(&self.workspace.tabs[index])
            });
        if let Some(index) = target {
            self.select_tab(index, cx);
        }
    }

    pub(crate) fn step_focus(&mut self, step: isize, w: &Window, cx: &mut Context<Self>) {
        let Some(hosts) = self.machines.hosts.upgrade() else {
            return;
        };

        let mut index = hosts.read(cx).focus_history.index;

        while let Some((next, location)) = hosts.read(cx).focus_history.adjacent(index, step) {
            index = next;
            if !self
                .workspace
                .focused_display_pane()
                .is_some_and(|id| location.matches(HostViewId::current(cx), id))
                && self.focus_in_host(location.host, w, cx, |app, cx| {
                    app.restore_pane(location.pane, cx)
                })
            {
                hosts.update(cx, |hosts, _| hosts.focus_history.index = index);
                return;
            }
        }
    }

    pub(crate) fn focus_attached_pane(&mut self, id: PaneId, cx: &mut Context<Self>) -> bool {
        self.restore_pane(self.workspace.pane_focus(id), cx)
    }

    pub(crate) fn restore_pane(
        &mut self,
        PaneFocus { id, scoped }: PaneFocus,
        cx: &mut Context<Self>,
    ) -> bool {
        let anchor = self.workspace.file_panes.anchor(id);
        let Some(index) = self.workspace.tabs.containing(anchor) else {
            return false;
        };

        if index == self.workspace.tabs.active() {
            self.focus_id(id, cx);
            if self.workspace.focused_display_pane() != Some(id) {
                return false;
            }
            self.workspace.scope_to_tab(&mut self.input, index, scoped);
        } else {
            if !self.raise_floating_pane(index, anchor) {
                return false;
            }

            self.workspace.scope_to_tab(&mut self.input, index, scoped);
            self.workspace.file_panes.select(anchor, id);
            self.workspace.tabs[index].layout.focus_visible_pane(anchor);
            self.show_tab(index, cx);
            self.publish_selection();
            self.workspace.save();
            cx.notify();
        }

        true
    }

    pub(crate) fn focus_view_pane(
        &mut self,
        host: HostViewId,
        pane: PaneId,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.focus_in_host(host, w, cx, |app, cx| app.focus_attached_pane(pane, cx)) {
            self.run(&Command::Action(Builtin::FindPane), w, cx);
            if let Some(Palette {
                page: Page::Panes { .. },
                notice,
                ..
            }) = &mut self.overlay.palette
            {
                *notice = Some("Pane is no longer available".into());
            }
        }
    }
}

impl WorkspaceView {
    pub(crate) fn remember_focus(
        &mut self,
        machines: &Machines,
        w: &Window,
        cx: &mut Context<Desktop>,
    ) {
        let Some(id) = self.focused_display_pane().filter(|_| {
            machines.is_visible_host(cx) && w.is_window_active() && self.active_tab_in_scope()
        }) else {
            self.report_terminal_focus(None);
            return;
        };

        self.report_terminal_focus(self.focused_pane());
        let location = Location {
            host: HostViewId::current(cx),
            pane: self.pane_focus(id),
        };
        machines.update(cx, |hosts, _| {
            hosts.focus_history.remember(location);
        });
    }

    pub(crate) const fn pane_focus(&self, id: PaneId) -> PaneFocus {
        PaneFocus {
            id,
            scoped: self.preferences.session_scope.is_some(),
        }
    }

    fn last_local_tab_closed(&self) -> bool {
        self.host.is_this_computer()
            && self.tabs.len() == 1
            && self.layout().is_empty()
            && !self.catalog.entries().any(|tab| {
                tab.id != self.tabs.current().id
                    && tab
                        .layout
                        .blocks
                        .iter()
                        .any(|id| self.catalog.block(*id).is_some())
            })
    }

    fn last_in_scope(&self, entries: &[Location], host: HostViewId) -> Option<PaneId> {
        entries
            .iter()
            .rev()
            .filter(|location| location.host == host)
            .find_map(|location| {
                let index = self
                    .tabs
                    .containing(self.file_panes.anchor(location.pane.id))?;
                self.tab_in_scope(&self.tabs[index])
                    .then_some(location.pane.id)
            })
    }
}

#[test]
fn lean_focus_history() {
    fn visit(key: char) -> Location {
        let (host, id) = match key.to_ascii_lowercase() {
            'a' => (1, 1),
            'b' => (1, 2),
            'c' => (2, 1),
            _ => panic!("Unknown pane {key}"),
        };

        Location {
            host: HostViewId::fixture(host),
            pane: PaneFocus {
                id: crate::test_pane(id),
                scoped: key.is_ascii_uppercase(),
            },
        }
    }

    for line in include_str!("../../tests/fixtures/focus.tsv").lines() {
        let [keys, entries, index] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let mut history = FocusHistory::default();

        for key in keys.chars() {
            match key {
                '<' | '>' => {
                    let step = if key == '<' { -1 } else { 1 };
                    if let Some((index, _)) = history.adjacent(history.index, step) {
                        history.index = index;
                    }
                }
                _ => history.remember(visit(key)),
            }
        }

        assert_eq!(
            history.entries,
            entries.chars().map(visit).collect::<Vec<_>>(),
            "{line}"
        );
        assert_eq!(history.index, index.parse::<usize>().unwrap(), "{line}");
    }
}
