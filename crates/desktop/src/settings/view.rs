mod widgets;

use super::edit::{ColorSlot, Draft, Edits};
use super::{Input, Loaded, open_config, reload, system_light};
use crate::platform::login;
use crate::query::{Edit, Query};
use anyhow::Result;
use gpui::prelude::*;
use gpui::{
    Bounds, Context, FocusHandle, Global, KeyDownEvent, Keystroke, ScrollHandle, TitlebarOptions,
    Window, WindowBounds, WindowHandle, WindowOptions, px, size,
};
use kade_config::Terminal;
use kade_config::commands::Builtin;
use kade_config::theme::{Appearance, Theme};
use std::array;
use std::path::PathBuf;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Section {
    General,
    #[default]
    Appearance,
    Font,
    Cursor,
    Shortcuts,
}

impl Section {
    const ALL: [Self; 5] = [
        Self::General,
        Self::Appearance,
        Self::Font,
        Self::Cursor,
        Self::Shortcuts,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Cursor => "Cursor",
            Self::Appearance => "Appearance",
            Self::Font => "Font",
            Self::Shortcuts => "Shortcuts",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Search,
    Family,
    Color,
}

impl Field {
    const fn index(self) -> usize {
        match self {
            Self::Search => 0,
            Self::Family => 1,
            Self::Color => 2,
        }
    }
}

enum Notice {
    Error(String),
    Status(&'static str),
}

const fn is_primary(k: &Keystroke) -> bool {
    (k.modifiers.control || k.modifiers.platform) && !k.modifiers.alt && !k.modifiers.shift
}

fn matches(query: &str, labels: &[&str]) -> bool {
    query.split_whitespace().all(|word| {
        labels
            .iter()
            .any(|label| label.to_lowercase().contains(word))
    })
}
