use crate::platform::text::utf16_byte_range;
use crate::window;
use crate::window::Desktop;
use crate::window::input::InputState;
use gpui::{App, Bounds, InputHandler, Pixels, SharedString, UTF16Selection, WeakEntity, Window};
use kade_client::PaneId;
use kade_terminal::ScrollbackEdge;
use std::ops::Range;

pub(crate) struct Composition {
    pub(crate) pane: PaneId,
    pub(crate) text: SharedString,
    selection: Range<usize>,
    private: bool,
}

impl Composition {
    fn mark(
        previous: Option<&Self>,
        pane: PaneId,
        private: bool,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
    ) -> Option<Self> {
        let previous = previous.filter(|state| state.pane == pane);
        let length = text.encode_utf16().count();
        let selected = selection
            .filter(|range| utf16_byte_range(text, range.clone()).is_some())
            .unwrap_or(length..length);
        let (text, start) = replace_preedit(previous, range, text);

        (!text.is_empty()).then(|| Self {
            pane,
            private: private || previous.is_some_and(|state| state.private),
            text: text.into(),
            selection: start + selected.start..start + selected.end,
        })
    }

    pub(crate) fn observe_mode(&mut self, pane: PaneId, private: bool) {
        self.private |= self.pane == pane && private;
    }

    pub(crate) fn selected_bytes(&self) -> Range<usize> {
        utf16_byte_range(&self.text, self.selection.clone())
            .unwrap_or(self.text.len()..self.text.len())
    }
}

fn replace_preedit(
    previous: Option<&Composition>,
    range: Option<Range<usize>>,
    text: &str,
) -> (String, usize) {
    if let Some(previous) = previous
        && let Some(range) = range
        && let Some(bytes) = utf16_byte_range(&previous.text, range.clone())
    {
        let mut result = previous.text.to_string();
        result.replace_range(bytes, text);
        return (result, range.start);
    }

    (text.to_owned(), 0)
}

pub(crate) struct Handler {
    pub(crate) app: WeakEntity<Desktop>,
    pub(crate) pane: PaneId,
    pub(crate) cursor: Option<Bounds<Pixels>>,
}

impl InputHandler for Handler {
    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        let app = self.app.upgrade()?;
        let app = app.read(cx);

        app.accepts_composition(self.pane).then(|| UTF16Selection {
            range: app
                .input
                .composition(self.pane)
                .map_or(0..0, |state| state.selection.clone()),
            reversed: false,
        })
    }

    fn marked_text_range(&mut self, _: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        let app = self.app.upgrade()?;
        let state = app.read(cx).input.composition(self.pane)?;
        Some(0..state.text.encode_utf16().count())
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        let app = self.app.upgrade()?;
        let state = app.read(cx).input.visible_composition(self.pane)?;
        let bytes = utf16_byte_range(&state.text, range.clone())?;
        let text = state.text[bytes].to_owned();

        *actual = Some(range);
        Some(text)
    }

    #[cfg(any(target_os = "ios", target_os = "android"))]
    fn paste(&mut self, item: gpui::ClipboardItem, _: &mut Window, cx: &mut App) {
        if let Some(text) = item.text() {
            window::update_if_alive(&self.app, cx, |app, cx| {
                if app.accepts_composition(self.pane) {
                    app.paste_clipboard_text(kade_terminal::Paste::Text(text), cx);
                }
            });
        }
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        window::update_if_alive(&self.app, cx, |app, cx| {
            if app.accepts_composition(self.pane) {
                let (commit, _) = replace_preedit(app.input.composition(self.pane), range, text);
                app.commit_terminal_text(&commit, cx);
            }
        });

        window.invalidate_character_coordinates();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window::update_if_alive(&self.app, cx, |app, cx| {
            if app.accepts_composition(self.pane) {
                let Some(pane) = app.workspace.panes().get(&self.pane) else {
                    return;
                };

                app.input.keyboard.composition = Composition::mark(
                    app.input.keyboard.composition.as_ref(),
                    self.pane,
                    pane.private_input,
                    range,
                    text,
                    selection,
                );

                if app.input.keyboard.composition.is_some()
                    && let Some(terminal) = app.workspace.screen_mut(self.pane)
                {
                    terminal.scroll_to_edge(ScrollbackEdge::Bottom);
                }

                cx.notify();
            }
        });

        window.invalidate_character_coordinates();
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut App) {
        window::update_if_alive(&self.app, cx, |app, cx| {
            if app.input.composition(self.pane).is_some() {
                app.input.keyboard.composition = None;
                cx.notify();
            }
        });
    }

    fn accepts_text_input(&mut self, _: &mut Window, cx: &mut App) -> bool {
        self.app
            .upgrade()
            .is_some_and(|app| app.read(cx).accepts_composition(self.pane))
    }

    fn text_length_utf16(&mut self, _: &mut Window, cx: &mut App) -> Option<usize> {
        let app = self.app.upgrade()?;
        let app = app.read(cx);

        app.accepts_composition(self.pane).then(|| {
            app.input
                .composition(self.pane)
                .map_or(0, |state| state.text.encode_utf16().count())
        })
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut App) {
        window::update_if_alive(&self.app, cx, |app, cx| {
            if app.accepts_composition(self.pane)
                && let Some(state) = app
                    .input
                    .keyboard
                    .composition
                    .as_mut()
                    .filter(|state| state.pane == self.pane)
                && utf16_byte_range(&state.text, range.clone()).is_some()
            {
                state.selection = range;
                cx.notify();
            }
        });

        window.invalidate_character_coordinates();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.cursor
    }

    fn character_index_for_point(
        &mut self,
        _: gpui::Point<Pixels>,
        _: &mut Window,
        _: &mut App,
    ) -> Option<usize> {
        None
    }
}

impl Desktop {
    pub(crate) fn accepts_composition(&self, pane: PaneId) -> bool {
        !self.ui_has_keyboard()
            && self.workspace.layout().focused() == Some(pane)
            && self.workspace.active_tab_in_scope()
            && !self.workspace.undo_holds_input()
            && self
                .workspace
                .panes()
                .get(&pane)
                .is_some_and(|pane| !pane.status.is_closed())
    }
}

impl InputState {
    pub(crate) fn visible_composition(&self, pane: PaneId) -> Option<&Composition> {
        self.composition(pane).filter(|state| !state.private)
    }

    pub(crate) fn composition(&self, pane: PaneId) -> Option<&Composition> {
        self.keyboard
            .composition
            .as_ref()
            .filter(|text| text.pane == pane)
    }
}

#[cfg(test)]
mod tests {
    use super::{Composition, replace_preedit, utf16_byte_range};

    #[test]
    fn lean_preedit_privacy() {
        let cases = include_str!("../../../tests/fixtures/preedit-privacy.tsv");
        assert_eq!(cases.lines().count(), 21);

        for case in cases.lines() {
            let [prior, event, expected]: [&str; 3] =
                case.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let mut draft = (prior != "empty").then(|| Composition {
                pane: crate::test_pane(1),
                text: "start".into(),
                selection: 0..0,
                private: prior == "hidden",
            });

            match event {
                "mark" | "mark-private" | "clear" => {
                    let text = if event == "clear" { "" } else { "next" };
                    draft = Composition::mark(
                        draft.as_ref(),
                        crate::test_pane(1),
                        event == "mark-private",
                        None,
                        text,
                        None,
                    );
                }
                "echo" | "hide" | "other-echo" | "other-hide" => {
                    if let Some(marked) = &mut draft {
                        let pane = if event.starts_with("other-") { 2 } else { 1 };
                        marked.observe_mode(crate::test_pane(pane), event.ends_with("hide"));
                    }
                }
                _ => panic!("Unknown change in {case}"),
            }

            let actual = match draft {
                None => "empty",
                Some(marked) if marked.private => "hidden",
                Some(_) => "visible",
            };
            assert_eq!(actual, expected, "{case}");
        }
    }

    #[test]
    fn lean_preedit_ranges() {
        let cases = include_str!("../../../tests/fixtures/preedit.tsv");
        assert_eq!(cases.lines().count(), 150);

        for case in cases.lines() {
            let [text, start, end, expected]: [&str; 4] =
                case.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let previous = Composition {
                pane: crate::test_pane(1),
                private: false,
                text: text.into(),
                selection: start.parse().unwrap()..end.parse().unwrap(),
            };

            let range = previous.selection.clone();
            let bytes = utf16_byte_range(text, range.clone());
            let (edited, offset) = replace_preedit(Some(&previous), Some(range), "犬𝗔");

            if expected == "-" {
                assert_eq!(bytes, None, "{case}");
                assert_eq!((edited.as_str(), offset), ("犬𝗔", 0), "{case}");
            } else {
                let selected = previous.selected_bytes();
                assert_eq!(bytes, Some(selected.clone()), "{case}");
                assert_eq!(offset, previous.selection.start, "{case}");

                let actual = format!("{}:{}:{edited}", selected.start, selected.end);
                assert_eq!(actual, expected, "{case}");
            }
        }
    }

    #[test]
    fn an_update_without_a_range_replaces_the_whole_preedit() {
        let previous = Composition {
            pane: crate::test_pane(1),
            private: false,
            text: "a😀猫z".into(),
            selection: 3..4,
        };

        assert_eq!(
            replace_preedit(Some(&previous), None, "犬"),
            ("犬".into(), 0)
        );
    }
}
