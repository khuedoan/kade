use super::{Scheme, TerminalColors, Theme, ThemeMode};
use crate::Error;
use crate::lua::{self, Result};
use mlua::{Table, Value};

impl Scheme {
    fn update(&mut self, input: &Table) -> Result<()> {
        let ui = &mut self.ui;
        let terminal = &mut self.terminal;

        for (field, value) in lua::entries(input)? {
            let color = || rgb(&value).map_err(|e| e.at(&field));
            match field.as_str() {
                "canvas" => ui.canvas = color()?,
                "chrome" => ui.chrome = color()?,
                "surface" => ui.surface = color()?,
                "selection" => ui.selection = color()?,
                "edge" => ui.edge = color()?,
                "focus" => ui.focus = color()?,

                "text" => ui.text = color()?,
                "title" => ui.title = color()?,
                "muted" => ui.muted = color()?,

                "sidebar_text" => ui.sidebar_text = Some(color()?),
                "sidebar_title" => ui.sidebar_title = Some(color()?),
                "sidebar_muted" => ui.sidebar_muted = Some(color()?),

                "accent" => ui.accent = color()?,
                "warning" => ui.warning = color()?,
                "error" => ui.error = color()?,
                "success" => ui.success = color()?,
                "overlay" => ui.overlay = color()?,

                "foreground" => terminal.foreground = color()?,
                "background" => terminal.background = color()?,
                "cursor" => terminal.cursor = color()?,
                "selection_foreground" => terminal.selection_foreground = color()?,
                "selection_background" => terminal.selection_background = color()?,
                "auto_contrast" => terminal.auto_contrast = lua::boolean(&value)?,
                "force_palette_for_text" => terminal.force_palette_for_text = lua::boolean(&value)?,
                "palette" => terminal.update_palette(lua::table(&value)?)?,
                _ => return Err(Error::UnknownField("theme color", field)),
            }
        }

        Ok(())
    }
}

impl TerminalColors {
    fn update_palette(&mut self, colors: &Table) -> Result<()> {
        for item in colors.pairs::<Value, Value>() {
            let (index, color) = item?;
            let index =
                lua::integer(&index, u8::MIN, u8::MAX).map_err(|e| e.at("palette index"))?;
            let color = rgb(&color).map_err(|e| e.at(format!("palette[{index}]")))?;
            self.palette.insert(index, color);
        }

        Ok(())
    }
}

fn rgb(value: &Value) -> Result<u32> {
    lua::string(value)?
        .strip_prefix('#')
        .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|digits| u32::from_str_radix(digits, 16).ok())
        .ok_or(Error::Constraint("Expected #RRGGBB"))
}

impl Theme {
    pub(crate) fn parse(input: &Table) -> Result<Self> {
        let mut theme = Self::default();
        for (field, value) in lua::entries(input)? {
            match field.as_str() {
                "mode" => {
                    theme.mode = match lua::string(&value)?.as_str() {
                        "light" => ThemeMode::Light,
                        "dark" => ThemeMode::Dark,
                        "system" => ThemeMode::System,
                        _ => {
                            return Err(Error::Constraint(
                                "theme.mode must be light, dark, or system",
                            ));
                        }
                    }
                }
                "dark" => theme
                    .dark
                    .update(lua::table(&value)?)
                    .map_err(|e| e.at("theme.dark"))?,
                "light" => theme
                    .light
                    .update(lua::table(&value)?)
                    .map_err(|e| e.at("theme.light"))?,
                _ => return Err(Error::UnknownField("theme", field)),
            }
        }

        Ok(theme)
    }
}
