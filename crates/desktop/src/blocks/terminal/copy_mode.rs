mod key;

use self::key::Effect;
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
