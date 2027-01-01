use super::WorkspaceView;
use super::grid::{Grid, PaneClock};
use crate::actions::ScrollAction;
use crate::blocks::preview::Target;
use crate::components::feedback::Feedback;
use crate::settings::Settings;
use crate::sidebar::{FocusMode, Sidebar};
use crate::window::Desktop;
use gpui::{Context, Keystroke, Modifiers};
use kade_client::PaneId;
use kade_client::terminal::ScreenStatus as Status;
use kade_protocol::terminal::{Claim, Input, Intent, KeyAction};
use kade_terminal::ScrollbackEdge;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Recovery {
    Wait,
    Resume,
    Interrupt,
}

fn recover(status: &Status, key: &Keystroke, action: KeyAction) -> Recovery {
    if !status.has_screen() || !matches!(action, KeyAction::Press) {
        return Recovery::Wait;
    }

    match key.key.as_str() {
        "escape" if key.modifiers == Modifiers::default() => Recovery::Resume,
        "c" if key.modifiers == Modifiers::control() => Recovery::Interrupt,
        _ => Recovery::Wait,
    }
}
impl WorkspaceView {
    pub(crate) fn scroll_terminal(
        &mut self,
        id: PaneId,
        clock: &PaneClock,
        feedback: &mut Feedback,
        action: ScrollAction,
        cx: &mut Context<Desktop>,
    ) {
        let Some(pane) = self.blocks.terminals.get_mut(&id) else {
            return;
        };

        let Some(terminal) = &mut pane.terminal else {
            return;
        };
        pane.scrollbar.reveal(clock);
        match action {
            ScrollAction::By(amount) => {
                terminal.scroll_by(amount);
            }
            ScrollAction::Edge(edge) => {
                terminal.scroll_to_edge(edge);
            }
            ScrollAction::Prompt { older } => {
                if let Err(error) = terminal.jump_to_prompt(older) {
                    feedback.show(format!("Cannot jump to the prompt. {error}"), cx);
                }
            }
        }
    }

    pub(crate) fn focus_sidebar_open(&self, sidebar: &Sidebar) -> bool {
        sidebar.focus_mode() == Some(FocusMode::Sidebar) && self.active_tab_in_scope()
    }

    pub(crate) fn paste_terminal_text(
        &mut self,
        settings: &Settings,
        text: &str,
        cx: &mut Context<Desktop>,
    ) -> bool {
        Input::clipboard(text.to_owned(), None)
            .is_ok_and(|input| self.send_terminal_input(settings, input, cx))
    }

    pub(crate) fn send_file_paths(
        &mut self,
        settings: &Settings,
        paths: &[String],
        cx: &mut Context<Desktop>,
    ) -> bool {
        kade_terminal::Emulator::quote_file_paths(paths)
            .is_ok_and(|text| self.paste_terminal_text(settings, &text, cx))
    }

    pub(crate) fn send_text_bytes(
        &mut self,
        settings: &Settings,
        bytes: Vec<u8>,
        cx: &mut Context<Desktop>,
    ) -> bool {
        self.send_terminal_input(settings, Input::UserBytes(bytes), cx)
    }

    pub(crate) fn send_terminal_input(
        &mut self,
        settings: &Settings,
        input: Input,
        cx: &mut Context<Desktop>,
    ) -> bool {
        if matches!(&input, Input::UserBytes(bytes) if bytes.is_empty())
            || matches!(&input, Input::Intent(view) if matches!(&view.intent, Intent::Paste { text, .. } if text.is_empty()))
            || matches!(self.pane_target(), Some(Target::File(_)))
        {
            return false;
        }

        let Some(focused) = self.layout().focused() else {
            return false;
        };
        self.wake_pane(settings, focused);
        let Some(pane) = self.blocks.terminals.get_mut(&focused) else {
            return false;
        };
        if pane.input_paused {
            return false;
        }

        self.focus_on_input = None;
        let Some(terminal) = pane.screen_mut() else {
            return false;
        };
        let selected = terminal.clear_selection().unwrap_or(false);
        let scrolled = terminal.scroll_to_edge(ScrollbackEdge::Bottom);
        let blinking = pane.blink.is_running();

        let sent = pane.send(input);
        pane.input_paused = !sent;

        if scrolled || selected || blinking || !sent {
            cx.notify();
        }

        sent
    }

    pub(crate) fn send_terminal_commit(
        &mut self,
        settings: &Settings,
        text: &str,
        cx: &mut Context<Desktop>,
    ) {
        self.send_terminal_input(
            settings,
            Input::Intent(Intent::Text(text.to_owned()).into()),
            cx,
        );
    }

    pub(crate) fn terminal_key_target(
        &mut self,
        key: &Keystroke,
        action: KeyAction,
        cx: &mut Context<Desktop>,
    ) -> Option<PaneId> {
        if !self.active_tab_in_scope() {
            return None;
        }
        let id = self.layout().focused()?;
        let pane = self.blocks.terminals.get_mut(&id)?;
        if !pane.input_paused {
            return Some(id);
        }

        let recovery = recover(&pane.status, key, action);
        if recovery == Recovery::Wait {
            return None;
        }

        pane.input_paused = false;
        cx.notify();
        (recovery == Recovery::Interrupt).then_some(id)
    }

    pub(crate) fn begin_terminal_replay(&mut self, id: PaneId) -> bool {
        let Some(pane) = self.blocks.terminals.get_mut(&id) else {
            return false;
        };
        let Some(tx) = pane.tx.as_mut() else {
            return false;
        };
        tx.begin_replay();
        true
    }

    pub(crate) fn finish_terminal_replay(&mut self, id: PaneId, pasted: bool) -> bool {
        let Some(pane) = self.blocks.terminals.get_mut(&id) else {
            return false;
        };
        let Some(tx) = pane.tx.as_mut() else {
            return false;
        };
        let result = tx.finish_replay();
        if !pasted || !pane.status.sent(result) {
            pane.input_paused = true;
            return false;
        }

        true
    }

    pub(crate) fn claim_pane(&mut self, id: PaneId, claim: Claim) {
        if self.focused_pane() == Some(id)
            && let Some(pane) = self.blocks.terminals.get_mut(&id)
            && pane.can_claim(claim)
        {
            pane.claim(claim);
        }
    }

    pub(crate) fn pause_pane_input(&mut self, pane: PaneId) {
        if let Some(pane) = self.blocks.terminals.get_mut(&pane) {
            pane.input_paused = true;
        }
    }

    pub(crate) fn send_pane_input(&mut self, pane: PaneId, input: Input) -> bool {
        self.blocks
            .terminals
            .get_mut(&pane)
            .is_some_and(|pane| pane.send(input))
    }

    pub(crate) fn reveal_terminal_scrollbar(&mut self, pane: PaneId, grid: &Grid) {
        if let Some(pane) = self.blocks.terminals.get_mut(&pane) {
            pane.scrollbar.reveal(&grid.pane_clock);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Recovery, Status, recover};
    use gpui::Keystroke;
    use kade_protocol::terminal::KeyAction;

    #[test]
    fn lean_keyboard_traces() {
        for line in include_str!("../../tests/fixtures/keyboard.tsv").lines() {
            let fields: [&str; 4] = line.split('\t').collect::<Vec<_>>().try_into().unwrap();
            let [status, action, chord, result] = fields;

            let status = match status {
                "live" => Status::Live,
                "busy" => Status::Backpressure,
                "connecting" => Status::Connecting,
                "disconnected" => Status::Disconnected,
                "closed" => Status::Closed("closed".into()),
                _ => panic!("{line}"),
            };

            let action = match action {
                "press" => KeyAction::Press,
                "repeat" => KeyAction::Repeat,
                "release" => KeyAction::Release,
                _ => panic!("{line}"),
            };

            let expected = match result {
                "wait" => Recovery::Wait,
                "resume" => Recovery::Resume,
                "interrupt" => Recovery::Interrupt,
                _ => panic!("{line}"),
            };

            let key = Keystroke::parse(chord).unwrap();
            assert_eq!(recover(&status, &key, action), expected, "{line}");
        }
    }
}
