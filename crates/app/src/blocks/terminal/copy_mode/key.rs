//! Interpret copy keys without access to the application or the clipboard.

use super::{CopyMode, Jump};
use anyhow::{Result, ensure};
use gpui::Keystroke;
use kade_terminal::{
    CharacterMotion, Emulator, Error, FindDirection, GridSize, ScrollbackEdge, SelectionShape,
    WordMotion,
};
use std::mem;

pub(super) enum Effect {
    Stay,
    Find,
    Exit(Option<String>),
}

impl CopyMode {
    pub(super) fn key(&mut self, key: &Keystroke, terminal: &mut Emulator) -> Result<Effect> {
        let GridSize { columns, rows } = terminal.dimensions();
        self.column = self.column.min(columns.saturating_sub(1));
        self.row = self.row.min(rows.saturating_sub(1));

        let name = key.key.as_str();
        let modifiers = key.modifiers;
        if !matches!(name, "escape" | "shift" | "alt" | "control" | "super")
            && let Some((motion, count)) = self.character_find.take()
        {
            if let Some(character) = key.key_char.as_deref().and_then(|text| text.chars().next()) {
                self.last_character = Some((character, motion));
                self.find_character(terminal, character, motion, count, false)?;
                self.select(terminal)?;
            }
            return Ok(Effect::Stay);
        }

        if let Some(digit) = name.parse::<u16>().ok().filter(|_| name.len() == 1)
            && !modifiers.modified()
            && (digit != 0 || self.count != 0)
        {
            self.count = (self.count * 10 + digit).min(999);
            return Ok(Effect::Stay);
        }

        let count = mem::take(&mut self.count).max(1);
        let shifted_navigation = modifiers.shift
            && matches!(
                name,
                "left" | "right" | "up" | "down" | "home" | "end" | "pageup" | "pagedown"
            );
        if shifted_navigation && self.shape.is_none() {
            self.shape = Some(SelectionShape::Character);
        }

        match name {
            "/" | "?" => {
                self.search_direction = if key.modifiers.shift || key.key == "?" {
                    FindDirection::Older
                } else {
                    FindDirection::Newer
                };
                return Ok(Effect::Find);
            }
            "n" => {
                if let Some(search) = &self.search {
                    terminal.prepare_copy_find(&search.query)?;
                    let direction = if modifiers.shift {
                        search.direction.reversed()
                    } else {
                        search.direction
                    };
                    self.jump = Some(Jump { direction, count });
                }
                return Ok(Effect::Stay);
            }

            "escape" if self.character_find.take().is_some() => return Ok(Effect::Stay),
            "escape" | "q" => return Ok(Effect::Exit(None)),
            "y" | "enter" | "d" if !modifiers.control && (name != "d" || modifiers.shift) => {
                let end = if name == "d" {
                    self.shape = None;
                    terminal.copy_line_edge(self.row, true)?.max(self.column)
                } else {
                    self.column
                };

                self.select_to(terminal, end)?;
                return Ok(Effect::Exit(terminal.copy_selection()?));
            }

            "v" => {
                let shape = if key.modifiers.control {
                    SelectionShape::Block
                } else if key.modifiers.shift {
                    SelectionShape::Line
                } else {
                    SelectionShape::Character
                };
                self.shape = (self.shape != Some(shape)).then_some(shape);
            }
            "o" if self.shape.is_some() => {
                if let Some((column, row)) = terminal.swap_selection_ends(self.column, self.row)? {
                    self.column = column;
                    self.row = row;
                }
            }

            "f" | "t" if !modifiers.control => {
                let motion = CharacterMotion {
                    backwards: modifiers.shift,
                    till: name == "t",
                };
                self.character_find = Some((motion, count));
                return Ok(Effect::Stay);
            }
            ";" | "," => {
                if let Some((character, mut motion)) = self.last_character {
                    motion.backwards ^= name == ",";
                    self.find_character(terminal, character, motion, count, true)?;
                }
            }
            _ if !self.motion(key, count, terminal)? => return Ok(Effect::Stay),
            _ => {}
        }

        self.select(terminal)?;
        Ok(Effect::Stay)
    }

    fn motion(&mut self, key: &Keystroke, count: u16, terminal: &mut Emulator) -> Result<bool> {
        let GridSize { columns, rows } = terminal.dimensions();
        let last_column = columns.saturating_sub(1);
        let last_row = rows.saturating_sub(1);
        let name = key.key.as_str();
        let modifiers = key.modifiers;

        match name {
            "h" | "m" | "l" if modifiers.shift => {
                self.row = match name {
                    "h" => 0,
                    "m" => last_row / 2,
                    _ => last_row,
                };
                self.column = terminal.copy_line_edge(self.row, false)?;
            }
            "left" if modifiers.platform => self.column = 0,
            "right" if modifiers.platform => self.column = last_column,
            "^" => self.column = terminal.copy_line_edge(self.row, false)?,
            "$" | "end" => {
                self.column = terminal.copy_line_edge(self.row, true)?;
            }
            "home" | "0" => self.column = 0,

            "w" | "b" | "e" if !modifiers.control => {
                let motion = match name {
                    "w" => WordMotion::Forward,
                    "b" => WordMotion::Backward,
                    _ => WordMotion::End,
                };

                self.advance(count, |x, y| {
                    terminal.move_by_word(x, y, motion, modifiers.shift)
                })?;
            }
            "left" | "right" if modifiers.alt => {
                let motion = if name == "left" {
                    WordMotion::Backward
                } else {
                    WordMotion::Forward
                };

                self.advance(count, |x, y| terminal.move_by_word(x, y, motion, false))?;
            }

            "left" | "h" => self.column = self.column.saturating_sub(count),
            "right" | "l" => self.column = self.column.saturating_add(count).min(last_column),

            "g" | "up" | "down" if name == "g" || modifiers.platform => {
                let top = name == "up" || name == "g" && !modifiers.shift;
                terminal.scroll_to_edge(if top {
                    ScrollbackEdge::Top
                } else {
                    ScrollbackEdge::Bottom
                });
                self.row = if top { 0 } else { last_row };
            }
            "up" | "k" => {
                terminal.scroll(-i32::from(count.saturating_sub(self.row)));
                self.row = self.row.saturating_sub(count);
            }
            "down" | "j" => {
                let target = self.row.saturating_add(count);
                terminal.scroll(i32::from(target.saturating_sub(last_row)));
                self.row = target.min(last_row);
            }

            "pageup" | "pagedown" | "u" | "d" | "b" | "f" | "y" | "e" => {
                let rows = i32::from(rows);
                let delta = match name {
                    "pageup" => -rows,
                    "pagedown" => rows,
                    _ if !modifiers.control => return Ok(false),
                    "u" => -(rows / 2).max(1),
                    "d" => (rows / 2).max(1),
                    "b" => -rows,
                    "f" => rows,
                    "y" => -1,
                    _ => 1,
                };

                terminal.scroll(delta * i32::from(count));
            }
            "{" | "}" => {
                self.row = terminal.copy_paragraph(self.row, name == "{", count)?;
                self.column = 0;
            }
            _ => return Ok(false),
        }

        Ok(true)
    }

    fn find_character(
        &mut self,
        terminal: &mut Emulator,
        character: char,
        motion: CharacterMotion,
        count: u16,
        repeat: bool,
    ) -> Result<()> {
        if let Some(column) =
            terminal.find_character((self.column, self.row), character, motion, count, repeat)?
        {
            self.column = column;
        }
        Ok(())
    }

    pub(super) fn advance(
        &mut self,
        count: u16,
        mut next: impl FnMut(u16, u16) -> Result<Option<(u16, u16)>, Error>,
    ) -> Result<bool, Error> {
        for index in 0..count {
            let Some((column, row)) = next(self.column, self.row)? else {
                return Ok(index > 0);
            };

            self.column = column;
            self.row = row;
        }

        Ok(count != 0)
    }

    pub(super) fn select(&self, terminal: &mut Emulator) -> Result<()> {
        self.select_to(terminal, self.column)
    }

    fn select_to(&self, terminal: &mut Emulator, end: u16) -> Result<()> {
        if self.shape.is_none() {
            terminal.start_selection(self.column, self.row, false)?;
        }

        let shape = self.shape.unwrap_or(SelectionShape::Character);
        ensure!(
            terminal.extend_selection_as(end, self.row, shape)?,
            "The selection anchor is no longer available"
        );
        Ok(())
    }
}

#[test]
fn a_lost_anchor_cannot_copy_the_previous_selection() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.feed(b"older text");
    terminal.start_selection(0, 0, false)?;
    assert!(terminal.extend_selection(4, 0)?);
    assert!(terminal.finish_selection());
    assert_eq!(terminal.copy_selection()?.as_deref(), Some("older"));

    let mut mode = CopyMode::new(crate::test_pane(1), 4, 0, (0, 0));
    mode.shape = Some(SelectionShape::Character);

    for key in ["l", "y"] {
        let error = mode
            .key(&Keystroke::parse(key)?, &mut terminal)
            .err()
            .expect("A lost selection must stop copy mode");
        assert_eq!(
            error.to_string(),
            "The selection anchor is no longer available"
        );
    }

    Ok(())
}
