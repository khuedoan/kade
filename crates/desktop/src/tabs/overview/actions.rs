use super::DraggedSelection;
use crate::actions::TabMark;
use crate::components::feedback::Feedback;
use crate::platform;
use crate::tabs::close::CloseRequest;
use crate::window::Desktop;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
use gpui::{Context, Keystroke, Modifiers};
use kade_protocol::WindowId;
use std::rc::Rc;

#[derive(Clone, Copy)]
pub(super) enum Action {
    Left,
    Right,
    Close,
    Session,
    Mute,
    Read,
    Unread,
}

impl Action {
    pub(super) fn from_key(key: &Keystroke) -> Option<Self> {
        if key.modifiers == Modifiers::alt() {
            return match key.key.as_str() {
                "left" => Some(Self::Left),
                "right" => Some(Self::Right),
                _ => None,
            };
        }

        if key.modifiers != Modifiers::default() {
            return None;
        }

        Some(match key.key.as_str() {
            "m" => Self::Mute,
            "r" => Self::Read,
            "u" => Self::Unread,
            "s" => Self::Session,
            "delete" | "x" => Self::Close,

            // The Mac keyboard labels its backward erase key "delete".
            #[cfg(target_os = "macos")]
            "backspace" => Self::Close,
            _ => return None,
        })
    }
}

pub(super) fn visible_selection(
    marked: &mut Rc<Vec<WindowId>>,
    visible: impl Fn(&WindowId) -> bool,
) -> Rc<Vec<WindowId>> {
    if !marked.iter().all(&visible) {
        Rc::make_mut(marked).retain(visible);
    }
    Rc::clone(marked)
}

fn toggle(marked: &mut Rc<Vec<WindowId>>, target: WindowId) {
    let marked = Rc::make_mut(marked);
    if let Some(index) = marked.iter().position(|&key| key == target) {
        marked.remove(index);
    } else {
        marked.push(target);
    }
}

impl Desktop {
    pub(super) fn overview_action(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(overview) = &self.overlay.tab_overview else {
            return;
        };

        let (visible, _) = self.workspace.overview_tabs(&self.overlay);
        let Some(marked) = ordered_selection(&visible, &overview.marked) else {
            return;
        };

        match action {
            Action::Mute => {
                self.workspace.toggle_tabs_mute(&overview.marked);
                platform::refresh_badge(cx);
            }
            Action::Read => self
                .workspace
                .apply_tab_mark(&overview.marked, TabMark::Read),
            Action::Unread => self
                .workspace
                .apply_tab_mark(&overview.marked, TabMark::Unread),
            _ if !self.workspace.catalog().connected() => return,
            Action::Session => self.overlay.open_selection_sessions(
                &mut self.workspace,
                &mut self.input,
                overview.marked.to_vec(),
            ),
            Action::Close => {
                if let Some(close) = CloseRequest::tabs(&self.workspace, &self.settings, &marked) {
                    self.request_close(close, cx);
                } else {
                    self.feedback
                        .show("Wait for the selected tabs to connect.", cx);
                }
            }
            Action::Left | Action::Right => {
                let (edge, step) = match action {
                    Action::Left => (marked[0], -1),
                    _ => (marked[marked.len() - 1], 1),
                };
                if let Some(position) = self.workspace.move_target(edge, step) {
                    self.workspace
                        .move_selection(&mut self.feedback, &marked, position);
                }
            }
        }

        cx.notify();
    }
}

impl Overlay {
    pub(super) fn mark_overview_tab(&mut self, target: WindowId, slot: usize) {
        let Some(overview) = &mut self.tab_overview else {
            return;
        };

        overview.selected = target;

        if let Some((position, _)) = &mut overview.revealed {
            *position = slot;
        }

        toggle(&mut overview.marked, target);
    }
}

impl WorkspaceView {
    pub(super) fn drop_overview_tabs(
        &mut self,
        overlay: &Overlay,
        feedback: &mut Feedback,
        drag: &DraggedSelection,
        target: WindowId,
        cx: &mut Context<Desktop>,
    ) {
        let Some(view) = &overlay.tab_overview else {
            return;
        };
        if !drag.can_drop(&view.marked, target) {
            return;
        }

        let (visible, _) = self.overview_tabs(overlay);
        let Some(marked) = ordered_selection(&visible, &drag.marked) else {
            return;
        };
        if visible.contains(&target) {
            self.drop_tabs(feedback, &marked, drag.key, target);
            cx.notify();
        }
    }
}

fn ordered_selection(visible: &[WindowId], keys: &[WindowId]) -> Option<Vec<WindowId>> {
    let selected: Vec<_> = visible
        .iter()
        .copied()
        .filter(|id| keys.contains(id))
        .collect();
    (!selected.is_empty() && selected.len() == keys.len()).then_some(selected)
}

#[cfg(test)]
mod tests {
    use super::{Action, DraggedSelection, Keystroke, Rc};
    use crate::session::test_tab;

    #[test]
    fn close_marked_tabs_with_the_platform_delete_key() {
        let closes = |key| {
            matches!(
                Action::from_key(&Keystroke::parse(key).unwrap()),
                Some(Action::Close)
            )
        };

        assert!(closes("delete") && closes("x"));
        assert_eq!(closes("backspace"), cfg!(target_os = "macos"));

        for key in [
            "alt-backspace",
            "ctrl-backspace",
            "cmd-backspace",
            "shift-delete",
        ] {
            assert!(!closes(key), "{key}");
        }
    }

    #[test]
    fn lean_overview_drag() {
        let ids = ["a", "b", "c"].map(test_tab);
        let decode = |keys: &str| {
            keys.trim_start_matches('-')
                .bytes()
                .map(|key| ids[usize::from(key - b'0')])
                .collect::<Vec<_>>()
        };

        for line in include_str!("../../../tests/fixtures/overview-drag.tsv").lines() {
            let [first, second, marked, allowed]: [&str; 4] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let mut current = Rc::new(ids[..2].to_vec());
            let drag = DraggedSelection {
                key: ids[0],
                marked: Rc::clone(&current),
            };

            for event in [first, second] {
                match event {
                    "toggle0" => super::toggle(&mut current, ids[0]),
                    "toggle1" => super::toggle(&mut current, ids[1]),
                    "hide1" => {
                        super::visible_selection(&mut current, |id| *id != ids[1]);
                    }
                    "hide2" => {
                        super::visible_selection(&mut current, |id| *id != ids[2]);
                    }
                    "reopen" => current = Rc::default(),
                    _ => panic!("invalid event {event}"),
                }
            }

            let targets = ids
                .into_iter()
                .filter(|&id| drag.can_drop(&current, id))
                .collect::<Vec<_>>();
            assert_eq!(current.as_ref(), &decode(marked), "{line}");
            assert_eq!(targets, decode(allowed), "{line}");
        }
    }
}
