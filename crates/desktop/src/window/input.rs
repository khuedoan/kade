mod pending;
mod startup;

pub(crate) use self::pending::{PendingEvent, PendingInput};
use self::startup::StartupInput;
use crate::actions::shortcuts::{KeyMatch, Shortcuts};
use crate::actions::{ClipboardAction, Command, Page, shortcuts};
use crate::blocks::preview::Target;
use crate::blocks::terminal;
use crate::blocks::terminal::copy_mode::CopyMode;
use crate::blocks::terminal::ime::Composition;
use crate::blocks::terminal::insert::{Insertion, PendingInsert, PendingPaste};
use crate::components::query_field::FieldOwner as _;
use crate::platform::keyboard::option_key_mode;
#[cfg(target_os = "macos")]
use crate::platform::macos::{MenuCommand, window_action};
use crate::query::Edit;
use crate::settings::Settings;
use crate::tabs::drag::{DragLabel, TabTarget};
use crate::window::Desktop;
use crate::window::overlay::Overlay;
use crate::window::pointer::{LinkPress, Press};
use crate::workspace::WorkspaceView;
use crate::workspace::drag::PaneDrag;
#[cfg(target_os = "linux")]
use gpui::Modifiers;
use gpui::{ClipboardEntry, Context, KeyDownEvent, KeyUpEvent, Keystroke, WeakEntity, Window};
use kade_client::{PaneBinding, PaneId};
use kade_config::commands::Builtin;
#[cfg(target_os = "macos")]
use kade_config::key::option::OptionKeyInput;
use kade_protocol::SessionId;
use kade_protocol::api::client::InteractionKind;
use kade_protocol::terminal::KeyAction;
use kade_terminal::{Paste, PasteDecision};
use std::collections::{BTreeMap, HashSet};

pub(crate) struct ClosingPane {
    pub(crate) origin: Option<PaneId>,
    pub(crate) session: Option<SessionId>,
    pub(crate) destination: Option<PaneBinding>,
    pub(crate) input: PendingInput,
}

#[derive(Default)]
pub(crate) struct KeyboardState {
    startup: StartupInput,
    pub(crate) closing: Option<ClosingPane>,
    pub(super) held_keys: HeldKeys,
    pub(crate) composition: Option<Composition>,
    pub(crate) copy_mode: Option<CopyMode>,
    pub(crate) pending_insert: Option<PendingInsert>,
    pub(crate) pending_paste: Option<PendingPaste>,
}

#[derive(Default)]
pub(crate) struct PointerState {
    pub(super) presses: [Option<Press>; 3],
    pub(crate) pending_link: Option<LinkPress>,
    pub(crate) hovered_pane: Option<PaneId>,
}

#[derive(Default)]
pub(crate) struct DragState {
    pub(crate) pane: Option<PaneDrag>,
    pub(crate) window: Option<(TabTarget, WeakEntity<DragLabel>)>,
}

/// Key, pointer and drag gestures in progress.
pub(crate) struct InputState {
    pub(crate) keyboard: KeyboardState,
    pub(crate) pointer: PointerState,
    pub(crate) drag: DragState,
    pub(crate) shortcuts: Shortcuts,
}

impl InputState {
    pub(super) fn new(shortcuts: Shortcuts) -> Self {
        Self {
            keyboard: KeyboardState::default(),
            pointer: PointerState::default(),
            drag: DragState::default(),
            shortcuts,
        }
    }

    pub(crate) fn cancel_pane_input(&mut self, workspace: &mut WorkspaceView, id: PaneId) {
        self.cancel_startup_pane(id);
        self.reset_pane_input(workspace, id);
    }

    pub(crate) fn reset_pane_input(&mut self, workspace: &mut WorkspaceView, id: PaneId) {
        self.pointer.pending_link.take_if(|press| press.pane == id);
        self.drag
            .pane
            .take_if(|drag| matches!(drag, PaneDrag::Scroll(scroll) if scroll.pane == id));

        if let Some(terminal) = workspace.screen_mut(id) {
            terminal.cancel_wheel();
        }

        self.cancel_pane_insert(id);
        self.keyboard.held_keys.forget_pane(id);

        for button in &mut self.pointer.presses {
            button.take_if(|press| press.pane == id);
        }
    }

    pub(crate) fn leave_pane(
        &mut self,
        workspace: &mut WorkspaceView,
        overlay: &mut Overlay,
        previous: Option<PaneId>,
    ) {
        self.cancel_input_for(workspace, previous);
        if !workspace.undo_follows_focus() {
            workspace.cancel_undo();
        }
        self.exit_copy_mode(workspace);
        self.shortcuts.clear();

        if overlay.find_palette().is_some() {
            overlay.dismiss_palette(workspace, self);
        }
    }

    pub(crate) fn cancel_pending_input(&mut self, workspace: &mut WorkspaceView) {
        self.cancel_input_for(workspace, workspace.layout().focused());
        workspace.cancel_undo();
    }

    /// Forget everything the user holds down when the window shows another host.
    pub(crate) fn release_all(&mut self, workspace: &mut WorkspaceView) {
        self.cancel_pending_input(workspace);
        self.shortcuts.clear();
        self.keyboard.held_keys = HeldKeys::default();
        self.pointer.presses.fill(None);
    }

    fn cancel_input_for(&mut self, workspace: &mut WorkspaceView, previous: Option<PaneId>) {
        self.cancel_startup_input();
        workspace.cancel_opening_session();
        self.keyboard.closing = None;
        self.pointer.pending_link = None;
        self.drag
            .pane
            .take_if(|drag| matches!(drag, PaneDrag::Scroll(_)));

        if let Some(terminal) = previous.and_then(|id| workspace.screen_mut(id)) {
            terminal.cancel_wheel();
            terminal.cancel_deferred_copy();
        }

        self.keyboard.composition = None;
        self.keyboard.pending_paste = None;
    }

    pub(crate) fn cancel_redirected_undo(&mut self, workspace: &mut WorkspaceView) {
        if workspace.undo_input_redirected() {
            self.cancel_pending_input(workspace);
        }
    }

    fn terminal_press(
        &mut self,
        settings: &Settings,
        workspace: &mut WorkspaceView,
        k: &Keystroke,
        action: KeyAction,
        cx: &mut Context<Desktop>,
    ) {
        let Some(focused) = workspace.terminal_key_target(k, action, cx) else {
            return;
        };

        // XKB reports a dead key without text while composition is pending.
        #[cfg(target_os = "linux")]
        if k.key_char.is_none()
            && k.modifiers.is_subset_of(&Modifiers::shift())
            && terminal::single_char(&k.key).is_some()
        {
            return;
        }

        let option = option_key_mode(settings.config.terminal.option_key, k, cx);
        if let Some(input) = terminal::key_input(k, action, option)
            && workspace.send_terminal_input(settings, input, cx)
        {
            self.keyboard
                .held_keys
                .owners
                .insert(k.key.clone(), focused);
        }
    }
}

#[derive(Clone, Copy)]
enum KeyOwner {
    CloseReview,
    FileDialog,
    Overview,
    Copy,
    CopyFind,
    Find,
    Palette,
    Panel,
    Sidebar,
    File(PaneId),
}

impl KeyOwner {
    const fn captures_shortcuts(self) -> bool {
        match self {
            Self::CloseReview
            | Self::FileDialog
            | Self::Overview
            | Self::Copy
            | Self::CopyFind
            | Self::Find => true,
            Self::Palette | Self::Panel | Self::Sidebar | Self::File(_) => false,
        }
    }

    fn deliver(self, app: &mut Desktop, key: &Keystroke, w: &Window, cx: &mut Context<Desktop>) {
        match self {
            Self::CloseReview => (),
            Self::FileDialog => app.file_dialog_key(key, cx),
            Self::Overview => app.overview_key(key, w, cx),
            Self::Find => app.find_key(key, cx),
            Self::Copy | Self::CopyFind => app.handle_copy_mode_key(key, cx),
            Self::Palette => app.palette_key(key, w, cx),
            Self::Panel => app.panel_key(&key.key, w, cx),
            Self::Sidebar => app.focus_sidebar_key(key, w, cx),
            Self::File(id) => app.file_pane_key(id, key, cx),
        }
    }
}

#[derive(Default)]
pub(super) struct HeldKeys {
    owners: BTreeMap<String, PaneId>,
    suppressed: HashSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Release {
    Pane(PaneId),
    Pending,
    Ignore,
}

impl HeldKeys {
    pub(super) fn has_owner(&self) -> bool {
        !self.owners.is_empty()
    }

    fn forget_pane(&mut self, id: PaneId) {
        self.owners.retain(|_, owner| *owner != id);
    }

    fn suppress(&mut self, key: &Keystroke) {
        self.suppressed.insert(key.key.clone());
    }

    fn release(&mut self, key: &str, captured: bool) -> Release {
        let suppressed = self.suppressed.remove(key);

        match self.owners.remove(key) {
            Some(pane) => Release::Pane(pane),
            None if suppressed || captured => Release::Ignore,
            None => Release::Pending,
        }
    }
}

impl Desktop {
    fn composing_terminal_text(&self) -> bool {
        self.workspace
            .layout()
            .focused()
            .is_some_and(|id| self.input.composition(id).is_some() && self.accepts_composition(id))
    }

    fn run_shortcut(&mut self, command: &Command, w: &Window, cx: &mut Context<Self>) {
        match command {
            Command::Action(Builtin::OpenCommandPalette) => self.toggle_palette(cx),
            Command::Action(Builtin::CopyTerminalSelection) => {
                #[cfg(target_os = "macos")]
                if let Some(KeyOwner::File(id)) = self.key_owner() {
                    return self.copy_file_pane(id, cx);
                }
                self.terminal_clipboard(
                    self.workspace.layout().focused(),
                    ClipboardAction::Copy,
                    cx,
                );
            }
            Command::Action(Builtin::PasteIntoTerminal) => {
                self.terminal_clipboard(
                    self.workspace.layout().focused(),
                    ClipboardAction::Paste,
                    cx,
                );
            }
            _ => self.run(command, w, cx),
        }
    }

    pub(crate) fn terminal_clipboard(
        &mut self,
        pane: Option<PaneId>,
        action: ClipboardAction,
        cx: &mut Context<Self>,
    ) {
        if !self.workspace.active_tab_in_scope()
            || self.workspace.focus_sidebar_open(&self.sidebar)
            || matches!(self.workspace.pane_target(), Some(Target::File(_)))
        {
            return;
        }

        if matches!(action, ClipboardAction::Copy | ClipboardAction::Paste)
            && self.input.queue_pending_input(
                &mut self.workspace,
                &mut self.feedback,
                || PendingEvent::Clipboard(action),
                cx,
            )
        {
            return;
        }

        let Some(focused) = pane.filter(|&id| self.workspace.layout().focused() == Some(id)) else {
            return;
        };
        let can_paste = self
            .workspace
            .panes()
            .get(&focused)
            .is_some_and(|pane| !pane.input_paused && !pane.status.is_closed());
        let Some(terminal) = self.workspace.screen_mut(focused) else {
            return;
        };
        match action {
            ClipboardAction::SelectAll => {
                if let Err(error) = terminal.select_all() {
                    self.feedback
                        .show(format!("Cannot select scrollback. {error}"), cx);
                }
            }
            ClipboardAction::Copy => {
                if !terminal.defer_copy() {
                    match terminal.copy_selection() {
                        Ok(Some(text)) => self.client_control.copy_terminal_text(
                            &self.workspace,
                            focused,
                            text,
                            cx,
                        ),
                        Ok(None) => {}
                        Err(error) => {
                            self.feedback
                                .show(format!("Cannot copy selection. {error}"), cx);
                        }
                    }
                }
            }
            ClipboardAction::Paste if can_paste => {
                let Some(item) = self.workspace.view().read_clipboard(cx) else {
                    return;
                };

                if let Some(paths) = item.entries().iter().find_map(|entry| match entry {
                    ClipboardEntry::ExternalPaths(paths) => Some(paths),
                    _ => None,
                }) {
                    self.insert_paths(focused, paths.paths(), cx);
                } else if let Some(text) = item.text() {
                    self.paste_clipboard_text(Paste::Text(text), cx);
                } else if let Some(image) = item.into_entries().find_map(|entry| match entry {
                    ClipboardEntry::Image(image) => Some(image),
                    _ => None,
                }) {
                    self.paste_image(image, cx);
                }
            }
            ClipboardAction::Paste => {}
        }
    }

    pub(crate) fn paste_clipboard_text(&mut self, request: Paste, cx: &mut Context<Self>) {
        let Some(focused) = self.workspace.layout().focused() else {
            return;
        };
        let Some(claim) = self
            .workspace
            .panes()
            .get(&focused)
            .map(|pane| pane.claim_key)
        else {
            return;
        };
        let Some(terminal) = self.workspace.screen_mut(focused) else {
            return;
        };
        match terminal.clipboard_paste(request) {
            Ok(PasteDecision::Confirm(prompt)) => {
                self.input.keyboard.pending_insert = Some(PendingInsert {
                    pane: focused,
                    claim,
                    content: Insertion::Paste(prompt),
                });
                cx.notify();
            }
            Ok(PasteDecision::Write(input)) => {
                if self
                    .workspace
                    .send_terminal_input(&self.settings, input, cx)
                {
                    self.client_control.report_interaction(
                        &self.workspace,
                        focused,
                        InteractionKind::ClipboardPaste,
                    );
                }
            }
            Err(error) => self.feedback.show(format!("Cannot paste. {error}"), cx),
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn menu_command(
        &mut self,
        action: &MenuCommand,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.composing_terminal_text() || self.composing_field_text() {
            return;
        }

        let command = Command::from(action.0);
        let owner = self.key_owner();

        let shortcut = match action.0 {
            Builtin::SelectAllScrollback => Some("cmd-a"),
            Builtin::CopyTerminalSelection => Some("cmd-c"),
            Builtin::PasteIntoTerminal => Some("cmd-v"),
            _ => None,
        };
        if let Some(shortcut) = shortcut
            && let Some(field @ (KeyOwner::Find | KeyOwner::CopyFind | KeyOwner::Palette)) = owner
        {
            let key = Keystroke::parse(shortcut).expect("valid macOS edit shortcut");

            field.deliver(self, &key, window, cx);
        } else if !owner.is_some_and(KeyOwner::captures_shortcuts)
            && self.overlay.shortcut_allowed(self.panel.focused, &command)
        {
            self.run_shortcut(&command, window, cx);
        }
    }

    pub(super) fn key_down(
        &mut self,
        event: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        let key = &event.keystroke;
        if self.composing_field_text() {
            self.input.keyboard.held_keys.suppress(key);
            if key.key == "escape" {
                self.edit((), Edit::Cancel, cx);
            }
            return;
        }
        if event.prefer_character_input && key.key_char.is_some() && self.field_ref(()).is_some() {
            self.input.keyboard.held_keys.suppress(key);
            cx.propagate();
            return;
        }
        #[cfg(target_os = "macos")]
        if let Some(action) = window_action(event, &self.input.shortcuts, cx) {
            self.input.keyboard.held_keys.suppress(key);
            w.dispatch_action(action, cx);
            return;
        }

        if self.overlay.close_review.is_some() {
            self.input.keyboard.held_keys.suppress(key);
            self.close_review_key(event, w, cx);
            return;
        }

        if key.key == "escape"
            && (cx.stop_active_drag(w)
                || self.input.drag.pane.is_some()
                || self.input.pointer.pending_link.is_some())
        {
            self.input.pointer.pending_link = None;
            self.cancel_pane_drag();
            self.input.drag.window = None;

            if self
                .overlay
                .palette
                .as_ref()
                .is_some_and(|p| matches!(p.page, Page::Tabs { .. }))
            {
                self.overlay
                    .dismiss_palette(&mut self.workspace, &mut self.input);
            }

            self.input.keyboard.held_keys.suppress(key);
            cx.notify();
            return;
        }

        if event.is_held
            && (self.input.shortcuts.waiting() || matches!(key.key.as_str(), "enter" | "escape"))
            && self.input.keyboard.held_keys.suppressed.contains(&key.key)
        {
            return;
        }

        if event.prefer_character_input
            && let Some(text) = key.key_char.as_deref()
            && !self.ui_has_keyboard()
            && (!matches!(self.input.keyboard.startup, StartupInput::Inactive)
                || self
                    .workspace
                    .layout()
                    .focused()
                    .is_some_and(|id| self.accepts_composition(id)))
        {
            self.commit_terminal_text(text, cx);
            return;
        }

        self.press(event, w, cx);
    }

    pub(super) fn key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        match self
            .input
            .keyboard
            .held_keys
            .release(&key.key, self.ui_has_keyboard())
        {
            Release::Pane(id) => self.release_terminal_key(id, key, cx),
            Release::Pending => {
                self.input.queue_pending_input(
                    &mut self.workspace,
                    &mut self.feedback,
                    || PendingEvent::Key {
                        key: key.clone(),
                        action: KeyAction::Release,
                    },
                    cx,
                );
            }
            Release::Ignore => (),
        }
    }

    fn release_terminal_key(&mut self, id: PaneId, key: &Keystroke, cx: &Context<Self>) {
        let option = option_key_mode(self.settings.config.terminal.option_key, key, cx);
        if let Some(input) = terminal::key_input(key, KeyAction::Release, option) {
            self.workspace.send_pane_input(id, input);
        }
    }

    pub(crate) fn ui_has_keyboard(&self) -> bool {
        self.key_owner().is_some()
    }

    pub(crate) fn has_field_focus(&self) -> bool {
        matches!(
            self.key_owner(),
            Some(KeyOwner::Palette | KeyOwner::Find | KeyOwner::CopyFind)
        )
    }

    fn composing_field_text(&self) -> bool {
        self.field_ref(())
            .is_some_and(|field| field.query.is_composing())
    }

    fn key_owner(&self) -> Option<KeyOwner> {
        match self.overlay.palette.as_ref().map(|p| &p.page) {
            _ if self.overlay.close_review.is_some() => Some(KeyOwner::CloseReview),
            _ if self.previews.file_dialog_open(&self.input) => Some(KeyOwner::FileDialog),
            _ if self.overlay.tab_overview.is_some() => Some(KeyOwner::Overview),
            Some(Page::FindText { .. }) if self.input.keyboard.copy_mode.is_some() => {
                Some(KeyOwner::CopyFind)
            }
            Some(Page::FindText { .. }) => Some(KeyOwner::Find),
            Some(_) => Some(KeyOwner::Palette),
            None if self.input.keyboard.copy_mode.is_some() => Some(KeyOwner::Copy),
            None if self.panel.focused => Some(KeyOwner::Panel),
            None if self.workspace.focus_sidebar_open(&self.sidebar) => Some(KeyOwner::Sidebar),
            None => match self.workspace.pane_target() {
                Some(Target::File(id)) => Some(KeyOwner::File(id)),
                Some(Target::Terminal(_)) | None => None,
            },
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn handles_shortcuts(&self) -> bool {
        !self.composing_terminal_text()
            && !self.composing_field_text()
            && !self.key_owner().is_some_and(KeyOwner::captures_shortcuts)
    }

    fn press(&mut self, event: &KeyDownEvent, w: &Window, cx: &mut Context<Self>) {
        let k = &event.keystroke;
        if k.key == "escape"
            && self.overlay.palette.is_none()
            && (self.input.keyboard.pending_paste.take().is_some()
                || !self.previews.file_dialog_open(&self.input)
                    && self.feedback.cancel_download(cx))
        {
            self.input.keyboard.held_keys.suppress(k);
            cx.notify();
            return;
        }

        if self.composing_terminal_text() {
            return;
        }

        let owner = self.key_owner();
        let shortcut = if owner.is_some_and(KeyOwner::captures_shortcuts) {
            KeyMatch::Unbound
        } else {
            self.match_shortcut(event, cx)
        };

        let command = match shortcut {
            KeyMatch::Default => shortcuts::default_command(k)
                .filter(|command| self.overlay.shortcut_allowed(self.panel.focused, command)),
            KeyMatch::Unbound => None,
            KeyMatch::Pending => {
                self.input.keyboard.held_keys.suppress(k);
                return;
            }
            KeyMatch::Run(command) => Some(command),
        };

        if let Some(command) = command {
            self.input.keyboard.held_keys.suppress(k);

            if event.is_held
                && (matches!(
                    command,
                    Command::Action(
                        Builtin::ClosePane
                            | Builtin::Quit
                            | Builtin::MovePanePreviousTab
                            | Builtin::MovePaneNextTab
                    )
                ) || cfg!(target_os = "macos")
                    && (k.modifiers.platform || k.modifiers.control)
                    && !matches!(
                        command,
                        Command::Action(
                            Builtin::IncreaseFontSize
                                | Builtin::DecreaseFontSize
                                | Builtin::ResetFontSize
                                | Builtin::SelectAllScrollback
                                | Builtin::CopyTerminalSelection
                                | Builtin::PasteIntoTerminal
                        )
                    ))
            {
                return;
            }

            self.run_shortcut(&command, w, cx);
            return;
        }

        if let Some(owner) = owner {
            self.input.cancel_startup_input();
            self.input.keyboard.held_keys.suppress(k);
            owner.deliver(self, k, w, cx);
            return;
        }

        if self.cancel_startup_key(k, event.is_held, cx) {
            return;
        }

        #[cfg(target_os = "macos")]
        if k.modifiers.alt
            && k.key_char.as_deref().is_none_or(str::is_empty)
            && let Some(mode) = option_key_mode(self.settings.config.terminal.option_key, k, cx)
            && terminal::option_input(k, mode) == Some(OptionKeyInput::InputMethod)
            && self
                .workspace
                .layout()
                .focused()
                .is_some_and(|id| self.accepts_composition(id))
        {
            cx.propagate();
            return;
        }

        let action = if event.is_held {
            KeyAction::Repeat
        } else {
            KeyAction::Press
        };
        if !self.input.queue_pending_input(
            &mut self.workspace,
            &mut self.feedback,
            || PendingEvent::Key {
                key: k.clone(),
                action,
            },
            cx,
        ) {
            self.input
                .terminal_press(&self.settings, &mut self.workspace, k, action, cx);
        }
    }

    fn file_dialog_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        if self.input.keyboard.pending_insert.is_none() {
            return self.preview_key(key, cx);
        }

        match key.key.as_str() {
            "escape" => self.finish_insert_prompt(false, cx),
            "enter" if key.modifiers.control => self.finish_insert_prompt(true, cx),
            _ => (),
        }
    }

    pub(crate) fn commit_terminal_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.input.keyboard.composition.take().is_some() {
            cx.notify();
        }

        if !matches!(self.workspace.pane_target(), Some(Target::File(_)))
            && !text.is_empty()
            && !self.input.queue_pending_input(
                &mut self.workspace,
                &mut self.feedback,
                || PendingEvent::Commit(text.to_owned()),
                cx,
            )
        {
            self.workspace
                .send_terminal_commit(&self.settings, text, cx);
        }
    }
}

impl Overlay {
    fn shortcut_allowed(&self, panel_focused: bool, command: &Command) -> bool {
        match command {
            Command::Action(
                Builtin::OpenCommandPalette | Builtin::FindPane | Builtin::FindTerminalText,
            ) => true,
            Command::Action(
                Builtin::IncreaseFontSize
                | Builtin::DecreaseFontSize
                | Builtin::ResetFontSize
                | Builtin::SelectAllScrollback,
            ) => self.palette.is_none(),
            Command::Action(Builtin::CopyTerminalSelection | Builtin::PasteIntoTerminal) => {
                self.palette.is_none() && !panel_focused
            }
            _ => self.palette.as_ref().is_none_or(|palette| {
                palette.pane_menu()
                    || matches!(palette.page, Page::Tabs { .. })
                        && matches!(
                            command,
                            Command::Action(Builtin::NewTab) | Command::JumpToTab(_)
                        )
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::Modifiers;

    #[test]
    fn lean_key_releases() {
        let expected = |label: &str| match label {
            "pending" => Release::Pending,
            "ignore" => Release::Ignore,
            id => Release::Pane(crate::test_pane(id.parse().unwrap())),
        };

        let key = Keystroke::parse("a").unwrap();

        for line in include_str!("../../tests/fixtures/releases.tsv").lines() {
            let [owner, closed, suppressed, captured, first, again, other]: [&str; 7] =
                line.split('\t').collect::<Vec<_>>().try_into().unwrap();

            let mut keys = HeldKeys::default();
            keys.owners.insert("b".into(), crate::test_pane(11));
            if owner != "0" {
                keys.owners
                    .insert(key.key.clone(), crate::test_pane(owner.parse().unwrap()));
            }

            if suppressed.parse().unwrap() {
                keys.suppress(&key);
            }

            if closed != "0" {
                keys.forget_pane(crate::test_pane(closed.parse().unwrap()));
            }

            assert_eq!(
                keys.release("a", captured.parse().unwrap()),
                expected(first),
                "{line}"
            );
            assert_eq!(keys.release("a", false), expected(again), "{line}");
            assert_eq!(keys.release("b", false), expected(other), "{line}");
            assert!(!keys.has_owner());
        }
    }

    #[test]
    fn extra_modifiers_do_not_take_clipboard_or_search_keys_from_the_pty() {
        for key in ["ctrl-shift-c", "ctrl-shift-v", "ctrl-shift-f"] {
            let mut chord = Keystroke::parse(key).unwrap();
            assert!(shortcuts::default_command(&chord).is_some());

            chord.modifiers.alt = true;
            assert!(shortcuts::default_command(&chord).is_none());

            chord.modifiers.alt = false;
            chord.modifiers.function = true;
            assert!(shortcuts::default_command(&chord).is_none());
        }
    }

    #[test]
    fn font_keys_keep_other_modifiers_available_to_the_terminal() {
        let mut key = Keystroke::parse(if cfg!(target_os = "macos") {
            "cmd-="
        } else {
            "ctrl-="
        })
        .unwrap();

        for (symbol, expected) in [
            ("=", Builtin::IncreaseFontSize),
            ("+", Builtin::IncreaseFontSize),
            ("-", Builtin::DecreaseFontSize),
            ("0", Builtin::ResetFontSize),
        ] {
            key.key = symbol.into();
            assert!(
                matches!(shortcuts::default_command(&key), Some(Command::Action(action)) if action == expected)
            );
        }

        key.key = "a".into();
        key.modifiers.shift = !cfg!(target_os = "macos");
        assert!(matches!(
            shortcuts::default_command(&key),
            Some(Command::Action(Builtin::SelectAllScrollback))
        ));

        key.modifiers.shift = !key.modifiers.shift;
        assert!(shortcuts::default_command(&key).is_none());

        key.modifiers.alt = true;
        assert!(shortcuts::default_command(&key).is_none());

        key.modifiers = Modifiers::none();
        assert!(shortcuts::default_command(&key).is_none());
    }
}
