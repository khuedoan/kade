use super::theme::{NamedTheme, Palette, ThemeName};
use super::{Source, parse_source};
use crate::actions::Command;
use crate::actions::shortcuts::Shortcuts;
#[cfg(target_os = "macos")]
use crate::platform::macos::window_shortcut_owner;
use anyhow::{Context as _, Result, ensure};
use kade_config::commands::Builtin;
use kade_config::key::option::OptionKeyBehavior;
use kade_config::theme::{
    Appearance, CursorEffect, CursorEffectMotion, MAX_FONT_SIZE, MIN_FONT_SIZE, TerminalColors,
    Theme, ThemeMode,
};
use kade_config::{CloseConfirmation, Terminal};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::Path;

pub(super) const FILE: &str = "desktop-settings.json";
const LIMIT: u64 = 128 * 1024;

#[derive(Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Edits {
    pub(super) mode: Option<ThemeMode>,
    dark: BTreeMap<ColorSlot, Rgb>,
    light: BTreeMap<ColorSlot, Rgb>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    themes: BTreeMap<ThemeName, Palette>,
    pub(super) font_family: Option<String>,
    pub(super) font_size: Option<u8>,
    pub(super) ligatures: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor_effect: Option<CursorEffect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor_effect_motion: Option<CursorEffectMotion>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) close_confirmation: Option<CloseConfirmation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) option_key: Option<OptionKeyBehavior>,
    pub(super) shortcuts: BTreeMap<String, String>,
}

#[derive(Clone, Copy)]
pub(super) enum CursorEdit {
    Effect(CursorEffect),
    Motion(CursorEffectMotion),
    Reset,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub(super) enum ColorSlot {
    Background,
    Foreground,
    Cursor,
    SelectionBackground,
    SelectionForeground,
    Ansi(u8),
}

impl TryFrom<String> for ColorSlot {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        Ok(match value.as_str() {
            "background" => Self::Background,
            "foreground" => Self::Foreground,
            "cursor" => Self::Cursor,
            "selection_background" => Self::SelectionBackground,
            "selection_foreground" => Self::SelectionForeground,
            _ => Self::Ansi(
                value
                    .parse()
                    .with_context(|| format!("Unknown color {value:?}"))?,
            ),
        })
    }
}

impl From<ColorSlot> for String {
    fn from(slot: ColorSlot) -> Self {
        match slot {
            ColorSlot::Background => "background",
            ColorSlot::Foreground => "foreground",
            ColorSlot::Cursor => "cursor",
            ColorSlot::SelectionBackground => "selection_background",
            ColorSlot::SelectionForeground => "selection_foreground",
            ColorSlot::Ansi(index) => return index.to_string(),
        }
        .into()
    }
}

impl ColorSlot {
    pub(super) const TEXT: [Self; 5] = [
        Self::Background,
        Self::Foreground,
        Self::Cursor,
        Self::SelectionBackground,
        Self::SelectionForeground,
    ];

    pub(super) fn label(self) -> String {
        match self {
            Self::Background => "Background",
            Self::Foreground => "Foreground",
            Self::Cursor => "Cursor",
            Self::SelectionBackground => "Selection background",
            Self::SelectionForeground => "Selection text",
            Self::Ansi(index) => return format!("ANSI color {index}"),
        }
        .into()
    }

    pub(super) fn get(self, colors: &TerminalColors) -> u32 {
        match self {
            Self::Background => colors.background,
            Self::Foreground => colors.foreground,
            Self::Cursor => colors.cursor,
            Self::SelectionBackground => colors.selection_background,
            Self::SelectionForeground => colors.selection_foreground,
            Self::Ansi(index) => colors.palette.get(&index).copied().unwrap_or_default(),
        }
    }

    pub(super) fn set(self, colors: &mut TerminalColors, rgb: Rgb) {
        let slot = match self {
            Self::Background => &mut colors.background,
            Self::Foreground => &mut colors.foreground,
            Self::Cursor => &mut colors.cursor,
            Self::SelectionBackground => &mut colors.selection_background,
            Self::SelectionForeground => &mut colors.selection_foreground,
            Self::Ansi(index) => colors.palette.entry(index).or_default(),
        };
        *slot = rgb.0;
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub(super) struct Rgb(u32);

impl Rgb {
    pub(super) const fn from_bytes(rgb: [u8; 3]) -> Self {
        Self(u32::from_be_bytes([0, rgb[0], rgb[1], rgb[2]]))
    }
}

impl TryFrom<String> for Rgb {
    type Error = anyhow::Error;

    fn try_from(value: String) -> Result<Self> {
        Self::try_from(value.as_str())
    }
}

impl TryFrom<&str> for Rgb {
    type Error = anyhow::Error;

    fn try_from(value: &str) -> Result<Self> {
        let digits = value.trim();
        let digits = digits.strip_prefix('#').unwrap_or(digits);
        ensure!(
            digits.len() == 6 && digits.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Enter a hex color such as #C0FFEE."
        );
        Ok(Self(u32::from_str_radix(digits, 16)?))
    }
}

impl From<Rgb> for String {
    fn from(rgb: Rgb) -> Self {
        hex(rgb.0)
    }
}

pub(super) fn hex(rgb: u32) -> String {
    format!("#{rgb:06X}")
}

impl Edits {
    pub(super) fn read(dir: &Path) -> Result<Self> {
        let path = dir.join(FILE);
        let Some(bytes) = kade_paths::read_private(&path, LIMIT)
            .with_context(|| format!("Cannot read {FILE}"))?
        else {
            return Ok(Self::default());
        };

        serde_json::from_slice(&bytes).with_context(|| format!("Invalid {FILE}"))
    }

    pub(super) fn save(&self, dir: &Path, expected: &Self) -> Result<Draft> {
        fs::create_dir_all(dir).context("Cannot open the configuration directory")?;
        let _lock = kade_paths::lock(&dir.join(".desktop-settings.lock"))
            .context("Cannot lock desktop settings. Try again.")?;
        let input = super::Input::read(dir)?;
        ensure!(
            input.edits == *expected,
            "Saved settings changed. Select Reload saved or Discard draft to get the latest settings."
        );
        let draft = Draft::try_new(&input.lua, self.clone())?;
        if self != expected {
            let mut data = serde_json::to_vec_pretty(self)?;
            data.push(b'\n');
            ensure!(data.len() as u64 <= LIMIT, "Desktop settings are too large");
            kade_paths::replace_private(&dir.join(FILE), |file| file.write_all(&data))
                .context("Cannot save desktop settings")?;
        }
        Ok(draft)
    }

    pub(super) const fn colors(&self, appearance: Appearance) -> &BTreeMap<ColorSlot, Rgb> {
        match appearance {
            Appearance::Dark => &self.dark,
            Appearance::Light => &self.light,
        }
    }

    pub(super) const fn colors_mut(
        &mut self,
        appearance: Appearance,
    ) -> &mut BTreeMap<ColorSlot, Rgb> {
        match appearance {
            Appearance::Dark => &mut self.dark,
            Appearance::Light => &mut self.light,
        }
    }

    pub(super) const fn themes(&self) -> &BTreeMap<ThemeName, Palette> {
        &self.themes
    }

    pub(super) fn check_theme(&self, theme: &NamedTheme) -> Result<()> {
        ensure!(
            self.themes
                .get(&theme.name)
                .is_none_or(|saved| saved == &theme.palette),
            "A different theme named {:?} is saved. Rename the file and import it again.",
            theme.name.as_str()
        );
        Ok(())
    }

    pub(super) fn apply_theme(&mut self, appearance: Appearance, theme: &NamedTheme) -> Result<()> {
        self.check_theme(theme)?;
        self.themes
            .entry(theme.name.clone())
            .or_insert_with(|| theme.palette.clone());
        self.colors_mut(appearance)
            .extend(theme.palette.iter().map(|(&slot, &color)| (slot, color)));
        Ok(())
    }

    pub(super) const fn set_cursor(&mut self, change: CursorEdit) {
        match change {
            CursorEdit::Effect(effect) => self.cursor_effect = Some(effect),
            CursorEdit::Motion(motion) => self.cursor_effect_motion = Some(motion),
            CursorEdit::Reset => {
                self.cursor_effect = None;
                self.cursor_effect_motion = None;
            }
        }
    }

    pub(super) const fn has_cursor_override(&self) -> bool {
        self.cursor_effect.is_some() || self.cursor_effect_motion.is_some()
    }

    pub(super) fn apply_appearance(&self, theme: &mut Theme, terminal: &mut Terminal) {
        if let Some(mode) = self.mode {
            theme.set_mode(mode);
        }
        for appearance in [Appearance::Dark, Appearance::Light] {
            for (&slot, &color) in self.colors(appearance) {
                slot.set(&mut theme.scheme_mut(appearance).terminal, color);
            }
        }
        if let Some(family) = &self.font_family {
            terminal.font_family = Some(family.clone());
        }
        if let Some(size) = self.font_size {
            terminal.font_size = Some(i32::from(size));
        }
        if let Some(ligatures) = self.ligatures {
            terminal.ligatures = Some(ligatures);
        }
        if let Some(effect) = self.cursor_effect {
            terminal.cursor_effect = effect;
        }
        if let Some(motion) = self.cursor_effect_motion {
            terminal.cursor_effect_motion = motion;
        }
    }

    pub(super) fn validate(&self) -> Result<()> {
        ensure!(
            self.themes.values().all(|palette| !palette.is_empty()),
            "Saved terminal themes must contain at least one color."
        );
        ensure!(
            self.font_family
                .as_deref()
                .is_none_or(Terminal::valid_font_family),
            "Enter a valid terminal font family."
        );
        ensure!(
            self.font_size
                .is_none_or(|size| (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&size)),
            "Font size must be between {MIN_FONT_SIZE} and {MAX_FONT_SIZE} points."
        );
        Ok(())
    }

    pub(super) fn apply_shortcuts(&self, shortcuts: Shortcuts) -> Result<Shortcuts> {
        let mappings = self.shortcuts.iter().map(|(name, key)| {
            let action =
                Builtin::parse(name).with_context(|| format!("Unknown action {name:?}"))?;
            ensure!(
                key.len() <= 64 && !key.contains('>') && !key.chars().any(char::is_control),
                "Record a single shortcut for {}.",
                action.label()
            );
            #[cfg(target_os = "macos")]
            if let Some(owner) = window_shortcut_owner(key) {
                anyhow::bail!("{key} is already assigned to {owner}");
            }
            Ok((action, key.clone()))
        });
        Ok(
            shortcuts.with_global_shortcuts(mappings.collect::<Result<_>>()?, |action| {
                Command::from(action)
            })?,
        )
    }
}

pub(super) struct Draft {
    pub(super) saved: Edits,
    pub(super) edits: Edits,
    base_theme: Theme,
    base_terminal: Terminal,
    base_close_confirmation: CloseConfirmation,
    base_shortcuts: Shortcuts,
    pub(super) shortcuts: Shortcuts,
}

impl Draft {
    pub(super) fn try_new(lua: &Source, edits: Edits) -> Result<Self> {
        let (config, base_shortcuts) = parse_source(lua)?;
        edits.validate()?;
        let shortcuts = edits.apply_shortcuts(base_shortcuts.clone())?;

        Ok(Self {
            saved: edits.clone(),
            edits,
            base_theme: config.theme,
            base_terminal: config.terminal,
            base_close_confirmation: config.workspace.close_confirmation,
            base_shortcuts,
            shortcuts,
        })
    }

    pub(super) fn close_confirmation(&self) -> CloseConfirmation {
        self.edits
            .close_confirmation
            .unwrap_or(self.base_close_confirmation)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn option_key(&self) -> OptionKeyBehavior {
        self.edits
            .option_key
            .unwrap_or(self.base_terminal.option_key)
    }

    pub(super) fn appearance(&self) -> (Theme, Terminal) {
        let mut theme = self.base_theme.clone();
        let mut terminal = self.base_terminal.clone();
        self.edits.apply_appearance(&mut theme, &mut terminal);
        (theme, terminal)
    }

    pub(super) fn set_color(&mut self, appearance: Appearance, slot: ColorSlot, rgb: Rgb) {
        let inherited = slot.get(&self.base_theme.scheme(appearance).terminal);
        let colors = self.edits.colors_mut(appearance);
        if rgb.0 == inherited && !self.saved.colors(appearance).contains_key(&slot) {
            colors.remove(&slot);
        } else {
            colors.insert(slot, rgb);
        }
    }

    pub(super) fn set_font_family(&mut self, family: &str) -> Result<()> {
        ensure!(
            family.is_empty() || Terminal::valid_font_family(family),
            "Enter a valid terminal font family."
        );
        let inherited = self.saved.font_family.is_none()
            && self.base_terminal.font_family.as_deref() == Some(family);
        self.edits.font_family = (!family.is_empty() && !inherited).then(|| family.to_owned());
        Ok(())
    }

    pub(super) fn assign(&mut self, action: Builtin, key: Option<String>) -> Result<()> {
        let mut edits = self.edits.clone();
        let id = action.invocation();
        if let Some(key) = key {
            edits.shortcuts.insert(id.into(), key);
        } else {
            edits.shortcuts.remove(id);
        }

        let shortcuts = edits.apply_shortcuts(self.base_shortcuts.clone())?;
        self.shortcuts = shortcuts;
        self.edits = edits;
        Ok(())
    }
}

#[cfg(test)]
mod tests;
