use anyhow::{Context as _, Result, ensure};
use kade_config::theme::{
    Appearance, CursorEffect, CursorEffectMotion, MAX_FONT_SIZE, MIN_FONT_SIZE, TerminalColors,
    Theme, ThemeMode,
};
use serde::{Deserialize, Serialize};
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
