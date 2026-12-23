mod key;

use self::key::Effect;
use crate::window::Desktop;
use crate::window::input::InputState;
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
}

impl InputState {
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
