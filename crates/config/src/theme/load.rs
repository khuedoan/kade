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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Config;
    use crate::theme::{CursorStyle, DARK, LIGHT};

    #[test]
    fn only_system_mode_follows_the_window_appearance() -> Result<()> {
        for (name, expected) in [
            ("dark", [DARK, DARK]),
            ("light", [LIGHT, LIGHT]),
            ("system", [DARK, LIGHT]),
        ] {
            let config = Config::parse(&format!("return {{ theme = {{ mode = '{name}' }} }}"))?;
            assert_eq!(config.theme.mode(), name);

            for (system_light, ui) in [false, true].into_iter().zip(expected) {
                let scheme = config.theme.resolve(system_light);
                assert_eq!(scheme.ui, ui, "{name} on a light window = {system_light}");
                assert_eq!(scheme.terminal.light, ui == LIGHT);
                assert_eq!(scheme.terminal.background, ui.canvas);
            }
        }

        Ok(())
    }

    #[test]
    fn sidebar_overrides_do_not_change_the_terminal_palette() -> Result<()> {
        let config = Config::parse(
            "return {theme={dark={sidebar_text='#123456', sidebar_title='#234567', sidebar_muted='#345678'}}}",
        )?;
        let scheme = config.theme.resolve(false);

        assert_eq!(scheme.ui.sidebar_text, Some(0x12_34_56));
        assert_eq!(scheme.ui.sidebar_title, Some(0x23_45_67));
        assert_eq!(scheme.ui.sidebar_muted, Some(0x34_56_78));
        assert_eq!(scheme.terminal, TerminalColors::default());

        Ok(())
    }

    #[test]
    fn lua_supplies_independent_light_and_dark_colors() -> Result<()> {
        let config = Config::parse(
            r##"
            local accent = "#Aabb00"
            return {
                theme = {
                    mode = "system",
                    dark = {accent = accent, palette = {[0] = accent, [255] = "#112233"}},
                    light = {cursor = accent, background = "#ffffff", auto_contrast=true},
                },
                terminal = { cursor_style = "bar" },
            }"##,
        )?;

        assert_eq!(config.terminal.cursor_style, CursorStyle::Bar);

        let dark = config.theme.resolve(false);
        assert_eq!(dark.ui.accent, 0xaa_bb_00);
        assert_eq!(dark.terminal.palette[&0], dark.ui.accent);
        assert_eq!(dark.terminal.palette[&255], 0x11_22_33);

        let light = config.theme.resolve(true);
        assert_eq!(light.terminal.cursor, dark.ui.accent);
        assert_eq!(light.terminal.background, 0xff_ff_ff);
        assert_eq!(light.ui, LIGHT);
        assert!(light.terminal.auto_contrast && !dark.terminal.auto_contrast);

        assert_eq!(Config::default().theme.resolve(true).ui, DARK);
        assert_eq!(
            Config::parse("return {theme={mode='light'}}")?
                .theme
                .resolve(false)
                .ui,
            LIGHT
        );

        Ok(())
    }

    #[test]
    fn text_mapping_is_opt_in_for_each_scheme() -> Result<()> {
        let defaults = Config::parse("return {theme={mode='system'}}")?;
        let custom = Config::parse(
            "return {theme={mode='system',light={force_palette_for_text=true},dark={force_palette_for_text=false}}}",
        )?;

        for light in [true, false] {
            assert!(
                !defaults
                    .theme
                    .resolve(light)
                    .terminal
                    .force_palette_for_text
            );
            assert_eq!(
                custom.theme.resolve(light).terminal.force_palette_for_text,
                light
            );
        }
        assert_eq!(
            defaults.theme.resolve(false).terminal,
            custom.theme.resolve(false).terminal
        );

        Ok(())
    }

    #[test]
    fn invalid_theme_or_cursor_rejects_the_whole_config() {
        for field in [
            "theme={mode='auto'}",
            "theme={light={bogus='#cccccc'}}",
            "theme={dark={text='#fff'}}",
            "theme={dark={cursor='#zzzzzz'}}",
            "theme={dark={palette={[256]='#000000'}}}",
            "theme={dark={palette={[-1]='#000000'}}}",
            "theme={dark={palette={red='#ff0000'}}}",
            "theme={light={force_palette_for_text=1}}",
            "theme={dark={force_palette_for_text='true'}}",
            "terminal={cursor_style='square'}",
        ] {
            assert!(
                Config::parse(&format!("return {{{field}}}")).is_err(),
                "{field}"
            );
        }
    }
}
