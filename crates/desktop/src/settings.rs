mod edit;
mod theme;
use crate::{components, layout, platform};
use kade_config::commands::Invocation;
use kade_config::theme::{MAX_FONT_SIZE, MIN_FONT_SIZE, TerminalColors, Theme};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use gpui::{App, Context, FontFallbacks, FontFeatures, Global, Window};
use kade_config::{ActionContext, Config, Effect};

use super::actions::shortcuts::Shortcuts;
use crate::actions::Command;

#[derive(Clone, Default, PartialEq, Eq)]
enum Source {
    #[default]
    Defaults,
    Lua(String),
}

impl Source {
    fn read(dir: &Path) -> Result<Self> {
        if let Some(source) = kade_config::read_source(&dir.join("config.lua"))? {
            return Ok(Self::Lua(source));
        }

        Ok(Self::Defaults)
    }
}

fn parse_source(source: &Source) -> Result<(Config, Shortcuts)> {
    use anyhow::Context as _;

    let (config, mut shortcuts) = match source {
        Source::Defaults => (Config::default(), Shortcuts::default()),
        Source::Lua(source) => parse_lua(source).context("Invalid config.lua")?,
    };
    shortcuts.install_defaults(Command::from)?;
    #[cfg(target_os = "macos")]
    platform::macos::check_hotkeys(&config.workspace)?;
    Ok((config, shortcuts))
}

pub(crate) fn parse_lua(source: &str) -> Result<(Config, Shortcuts)> {
    let mut config = Config::parse(source)?;
    let shortcuts = config.take_shortcuts(command_from_id, Command::CustomAction)?;
    Ok((config, shortcuts))
}

pub(crate) fn command_from_id(id: &str) -> Option<Command> {
    Invocation::parse(id).map(Command::from)
}
