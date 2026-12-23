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
