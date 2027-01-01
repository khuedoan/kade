mod key;

use self::key::Effect;
use crate::actions::{FindStatus, Page};
use crate::window::Desktop;
use crate::window::input::InputState;
use crate::window::overlay::Overlay;
use crate::workspace::WorkspaceView;
use anyhow::Result;
use gpui::{Context, Keystroke, Window};
use kade_client::PaneId;
use kade_terminal::{CharacterMotion, FindDirection, FindProgress, ScrollbackEdge, SelectionShape};
use std::collections::VecDeque;
use std::fmt::Display;

const MAX_DEFERRED_COPY_KEYS: usize = 64;

struct CopySearch {
    query: String,
    direction: FindDirection,
}

#[derive(Clone, Copy)]
struct Jump {
    direction: FindDirection,
    count: u16,
}

pub(crate) struct CopyMode {
    pane: PaneId,
    column: u16,
    row: u16,
    shape: Option<SelectionShape>,
    origin: (u64, u64),

    search_direction: FindDirection,
    search: Option<CopySearch>,
    jump: Option<Jump>,
    deferred_keys: VecDeque<Keystroke>,

    character_find: Option<(CharacterMotion, u16)>,
    last_character: Option<(char, CharacterMotion)>,
    count: u16,
}

impl CopyMode {
    fn new(pane: PaneId, column: u16, row: u16, origin: (u64, u64)) -> Self {
        Self {
            pane,
            column,
            row,
            shape: None,
            origin,
            search_direction: FindDirection::default(),
            search: None,
            jump: None,
            deferred_keys: VecDeque::new(),
            character_find: None,
            last_character: None,
            count: 0,
        }
    }
}

impl Desktop {
    fn copy_failed(&mut self, error: &impl Display, cx: &mut Context<Self>) {
        if self.overlay.find_palette().is_some() {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
        }

        self.input.exit_copy_mode(&mut self.workspace);
        self.feedback.show(format!("Cannot copy text. {error}"), cx);
    }

    pub(crate) fn handle_copy_mode_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        let Some(mode) = self.input.keyboard.copy_mode.as_mut() else {
            return;
        };

        if key.key == "escape" {
            self.input.cancel_copy_find();
        } else if mode.jump.is_some() {
            if mode.deferred_keys.len() < MAX_DEFERRED_COPY_KEYS {
                mode.deferred_keys.push_back(key.clone());
                cx.notify();
            }
            return;
        }

        self.dispatch_copy_mode_key(key, cx);
    }

    fn dispatch_copy_mode_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) {
        if self.overlay.find_palette().is_some() {
            self.find_key(key, cx);
            return;
        }

        let Some(mode) = &mut self.input.keyboard.copy_mode else {
            return;
        };
        let id = mode.pane;
        let Some(terminal) = self.workspace.screen_mut(id) else {
            self.input.keyboard.copy_mode = None;
            return;
        };

        match mode.key(key, terminal) {
            Ok(Effect::Find) => {
                if let Some(pane) = self.workspace.layout().focused() {
                    self.overlay
                        .open_find(&mut self.workspace, &mut self.input, pane);
                }
            }
            Ok(Effect::Exit(text)) => {
                if let Some(text) = text {
                    self.client_control
                        .copy_terminal_text(&self.workspace, id, text, cx);
                }
                self.input.exit_copy_mode(&mut self.workspace);
            }
            Ok(Effect::Stay) => {}
            Err(error) => self.copy_failed(&error, cx),
        }

        cx.notify();
    }

    pub(crate) fn step_find(&mut self, step: Option<FindDirection>, cx: &mut Context<Self>) {
        let focused = self.workspace.layout().focused();
        if let Some(mode) = self.input.keyboard.copy_mode.as_mut() {
            let Some(palette) = self
                .overlay
                .palette
                .as_ref()
                .filter(|p| !p.query.is_empty())
            else {
                return;
            };

            if let Some(terminal) = self.workspace.screen_mut(mode.pane) {
                let query = palette.query.as_str();
                if let Err(error) = terminal.prepare_copy_find(query) {
                    return self.copy_failed(&error, cx);
                }

                mode.search = Some(CopySearch {
                    query: query.to_owned(),
                    direction: mode.search_direction,
                });
                mode.jump = Some(Jump {
                    direction: step.unwrap_or(mode.search_direction),
                    count: 1,
                });
            }
        } else if let Some(direction) = step
            && let Some(terminal) = focused.and_then(|id| self.workspace.screen_mut(id))
            && let Err(error) = terminal.find_step(direction)
        {
            self.feedback
                .show(format!("Cannot select a match. {error}"), cx);
        }
    }

    pub(crate) fn update_find_status(&mut self, w: &Window, cx: &mut Context<Self>) {
        let focused = self.workspace.layout().focused();
        let loading = focused
            .and_then(|id| self.workspace.screen(id))
            .is_some_and(|screen| screen.loading_history());
        let pending = !loading && self.poll_copy_input(cx);
        if pending {
            w.request_animation_frame();
        }

        let Some(palette) = &mut self.overlay.palette else {
            return;
        };
        let Page::FindText { pane, status } = &mut palette.page else {
            return;
        };
        if Some(*pane) != focused {
            self.overlay
                .dismiss_palette(&mut self.workspace, &mut self.input);
            return;
        }

        *status = if loading {
            FindStatus::LoadingHistory
        } else if pending {
            FindStatus::Searching
        } else if !palette.query.is_empty()
            && let Some(owner) = self.workspace.screen_mut(*pane)
        {
            match owner.find_progress() {
                Ok(FindProgress { pending: true, .. }) => {
                    w.request_animation_frame();
                    FindStatus::Searching
                }
                Ok(progress) => FindStatus::Matches(progress.count),
                Err(error) => FindStatus::Failed(error.to_string()),
            }
        } else {
            FindStatus::Idle
        };
    }

    fn poll_copy_input(&mut self, cx: &mut Context<Self>) -> bool {
        loop {
            let other_palette =
                self.overlay.palette.is_some() && self.overlay.find_palette().is_none();
            if self.previews.file_dialog_open(&self.input) || other_palette {
                self.input.cancel_copy_find();
                return false;
            }

            match self
                .input
                .advance_copy_find(&mut self.workspace, &mut self.overlay)
            {
                Ok(true) => return true,
                Ok(false) => {}
                Err(error) => {
                    self.copy_failed(&error, cx);
                    return false;
                }
            }

            let Some(key) = self
                .input
                .keyboard
                .copy_mode
                .as_mut()
                .and_then(|mode| mode.deferred_keys.pop_front())
            else {
                return false;
            };

            self.dispatch_copy_mode_key(&key, cx);
        }
    }
}

impl InputState {
    pub(crate) fn enter_copy_mode(
        &mut self,
        workspace: &mut WorkspaceView,
        id: PaneId,
    ) -> Result<()> {
        let Some(terminal) = workspace.screen_mut(id) else {
            return Ok(());
        };

        terminal.align_scroll();
        let cursor = terminal.screen()?.cursor;
        let (column, row) = cursor.map_or((0, 0), |cursor| (cursor.column, cursor.row));
        let mode = CopyMode::new(id, column, row, terminal.scroll_position()?);

        mode.select(terminal)?;
        self.keyboard.copy_mode = Some(mode);
        Ok(())
    }

    pub(crate) fn exit_copy_mode(&mut self, workspace: &mut WorkspaceView) {
        if let Some(mode) = self.keyboard.copy_mode.take()
            && let Some(terminal) = workspace.screen_mut(mode.pane)
        {
            terminal.finish_find();
            if terminal.clear_selection().is_err() {
                tracing::warn!(pane = %mode.pane, "Cannot clear terminal selection");
            }

            let (original, bottom) = mode.origin;
            if original == bottom {
                terminal.scroll_to_edge(ScrollbackEdge::Bottom);
            } else {
                terminal.scroll_to_row(original);
            }
        }
    }

    pub(crate) fn cancel_copy_find(&mut self) {
        if let Some(mode) = self.keyboard.copy_mode.as_mut() {
            mode.jump = None;
            mode.deferred_keys.clear();
        }
    }

    fn advance_copy_find(
        &mut self,
        workspace: &mut WorkspaceView,
        overlay: &mut Overlay,
    ) -> Result<bool> {
        let find_field_open = overlay.find_palette().is_some();
        let Some(mode) = self.keyboard.copy_mode.as_mut() else {
            return Ok(false);
        };
        let Some(Jump { direction, count }) = mode.jump else {
            return Ok(false);
        };
        let Some(terminal) = workspace.screen_mut(mode.pane) else {
            return Ok(false);
        };

        if terminal.find_progress()?.pending {
            return Ok(true);
        }

        mode.jump = None;
        let found = mode.advance(count, |column, row| {
            terminal.move_to_copy_match(column, row, direction)
        })?;

        if found {
            mode.select(terminal)?;
            if find_field_open {
                overlay.accept_palette();
            }
        } else if find_field_open {
            mode.deferred_keys
                .retain(|key| matches!(key.key.as_str(), "backspace" | "delete"));
        } else {
            mode.deferred_keys.clear();
        }

        Ok(false)
    }
}

impl CopyMode {
    pub(crate) fn status(&self) -> String {
        if self.character_find.is_some() {
            "Type a character to find · Esc cancels".into()
        } else if self.count > 0 {
            format!("Copy mode · Count {}", self.count)
        } else {
            "Copy mode · F find character · V select · Y copy · Esc exit".into()
        }
    }
}
