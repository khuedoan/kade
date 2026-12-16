//! Resolve the local cursor preference without replacing an application's shape.
//! Ghostty keeps a shape for each screen and one blink mode for the terminal.

use crate::{Emulator, Result, theme};
use ghostty_vt::render::{Cursor, CursorVisualStyle, RenderState};
use ghostty_vt::terminal::{Mode, Terminal};

#[derive(Clone, Copy, Default)]
pub(super) struct CursorDefaults {
    style: theme::CursorStyle,
    blink: bool,
    pending_blink: bool,
}

impl CursorDefaults {
    pub(super) fn initialize(&mut self, terminal: &mut Terminal) -> Result<()> {
        terminal.set_default_cursor_blink(Some(self.blink))?;
        self.pending_blink = false;
        Ok(())
    }

    // The blink setter also resets the active shape if the last DECSCUSR
    // requested defaults, even if it was issued on the other screen.
    fn apply_blink(&mut self, terminal: &mut Terminal, state: &mut RenderState) -> Result<()> {
        if state.update(terminal)?.cursor_visual_style()? == CursorVisualStyle::BlockHollow {
            self.initialize(terminal)?;
        } else {
            self.pending_blink = true;
        }

        Ok(())
    }

    pub(super) fn restore(
        &mut self,
        terminal: &mut Terminal,
        state: &mut RenderState,
        uses_default: Option<bool>,
    ) -> Result<()> {
        self.pending_blink = false;
        if self.blink {
            if uses_default == Some(true) {
                self.apply_blink(terminal, state)?;
                if self.pending_blink {
                    terminal.set_mode(Mode::CURSOR_BLINKING, true)?;
                }
            } else {
                self.initialize(terminal)?;
            }
        }

        Ok(())
    }

    pub(super) fn resolve(
        &mut self,
        terminal: &mut Terminal,
        cursor: &mut Cursor,
    ) -> Result<theme::CursorStyle> {
        if cursor.visual_style == CursorVisualStyle::BlockHollow && self.pending_blink {
            self.initialize(terminal)?;
            cursor.blinking = terminal.mode(Mode::CURSOR_BLINKING)?;
        }

        Ok(match cursor.visual_style {
            CursorVisualStyle::Bar => theme::CursorStyle::Bar,
            CursorVisualStyle::Block => theme::CursorStyle::Block,
            CursorVisualStyle::Underline => theme::CursorStyle::Underline,
            _ => self.style,
        })
    }
}

impl Emulator {
    /// Set the local appearance of cursors that follow the user preference.
    ///
    /// # Errors
    /// Returns an error if Ghostty cannot update the blink mode.
    pub fn set_cursor_defaults(&mut self, style: theme::CursorStyle, blink: bool) -> Result<()> {
        let defaults = &mut self.cursor_defaults;
        if defaults.blink != blink {
            defaults.blink = blink;
            defaults.apply_blink(self.term.get(), &mut self.state)?;
            self.dirty = true;
        }

        if defaults.style != style {
            defaults.style = style;
            self.dirty = true;
        }

        Ok(())
    }
}
