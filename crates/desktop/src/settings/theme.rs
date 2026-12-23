mod iterm;

use super::edit::{ColorSlot, Rgb};
use anyhow::{Context as _, Result, ensure};
use kade_config::theme::{Appearance, TerminalColors};
use kade_paths::transfer;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read as _;
use std::num::ParseIntError;
use std::path::Path;
use std::str;

const FILE_LIMIT: u64 = 128 * 1024;

pub(super) type Palette = BTreeMap<ColorSlot, Rgb>;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub(super) struct ThemeName(String);

impl ThemeName {
    pub(super) fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ThemeName {
    type Error = anyhow::Error;

    fn try_from(name: String) -> Result<Self> {
        let trimmed = name.trim();
        ensure!(
            !trimmed.is_empty() && trimmed.len() <= 255 && !trimmed.chars().any(char::is_control),
            "Rename the theme file. Use a name of 1 to 255 bytes without control characters."
        );
        Ok(Self(trimmed.to_owned()))
    }
}

impl From<ThemeName> for String {
    fn from(name: ThemeName) -> Self {
        name.0
    }
}

pub(super) struct NamedTheme {
    pub(super) name: ThemeName,
    pub(super) palette: Palette,
}

impl NamedTheme {
    pub(super) fn read(path: &Path, appearance: Appearance) -> Result<Self> {
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .context("Rename the theme file. Use a UTF-8 name.")?;
        let mut name = stem.to_owned();
        let bytes = read_file(path)?;
        let palette = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("itermcolors"))
        {
            let preset = iterm::parse(&bytes, appearance)?;
            if preset.has_variants {
                name.push_str(match appearance {
                    Appearance::Light => " (Light)",
                    Appearance::Dark => " (Dark)",
                });
            }
            preset.colors
        } else {
            parse_ghostty(&bytes)?
        };
        ensure!(
            !palette.is_empty(),
            "No supported terminal colors found. Choose a Ghostty theme or an iTerm2 .itermcolors preset for this appearance."
        );
        Ok(Self {
            name: name.try_into()?,
            palette,
        })
    }

    pub(super) fn preview(&self, colors: &mut TerminalColors) {
        for (&slot, &color) in &self.palette {
            slot.set(colors, color);
        }
    }
}

fn read_file(path: &Path) -> Result<Vec<u8>> {
    let file = transfer::open_file(path, FILE_LIMIT)
        .context("Choose a regular theme file of 128 KiB or less")?;

    let mut bytes = Vec::new();
    file.take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .context("Cannot read the theme file")?;
    ensure!(
        bytes.len() as u64 <= FILE_LIMIT,
        "Choose a theme file of 128 KiB or less."
    );
    Ok(bytes)
}

fn parse_ghostty(bytes: &[u8]) -> Result<Palette> {
    let text = str::from_utf8(bytes).context("Choose a UTF-8 Ghostty theme file")?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut palette = Palette::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let number = index + 1;
        let (key, value) = line.split_once('=').with_context(|| {
            format!("Ghostty line {number} needs a setting in key = value form.")
        })?;

        let (slot, color) = match key.trim() {
            "background" => (ColorSlot::Background, value),
            "foreground" => (ColorSlot::Foreground, value),
            "cursor-color" => (ColorSlot::Cursor, value),
            "selection-background" => (ColorSlot::SelectionBackground, value),
            "selection-foreground" => (ColorSlot::SelectionForeground, value),
            "palette" => {
                let (index, color) = value.split_once('=').with_context(|| {
                    format!("Ghostty line {number} needs a palette entry such as 0=#202020.")
                })?;
                let index = palette_index(index.trim()).with_context(|| {
                    format!("Ghostty line {number} needs a palette index from 0 to 255.")
                })?;
                (ColorSlot::Ansi(index), color)
            }
            _ => continue,
        };
        let color = Rgb::try_from(color)
            .with_context(|| format!("Invalid color on Ghostty line {number}"))?;
        palette.insert(slot, color);
    }
    Ok(palette)
}

fn palette_index(index: &str) -> Result<u8, ParseIntError> {
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = index.strip_prefix(prefix) {
            return u8::from_str_radix(digits, radix);
        }
    }
    index.parse()
}

#[cfg(test)]
mod tests;
