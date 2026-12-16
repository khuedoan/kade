//! Evaluate configuration tables and resolve commands shared by actions and panels.

use super::action::{Action, ActionContext, Effect};
use super::bindings::Shortcuts;
use super::parameter::{Argument, Prompt};
use super::settings::{Terminal, Workspace};
use super::{Error, Result, source};
use crate::commands::ModeCommand;
use crate::panel::{Pane, Panel, Row, Target};
use crate::shortcuts::Engine;
use crate::theme::Theme;
use crate::{commands, lua};
use kade_protocol::api::client::prompt;
use mlua::{Lua, Table};
use std::collections::BTreeMap;
use std::mem;
use std::path::Path;

/// Validated Lua settings and the state needed to run actions and render panels.
#[derive(Default)]
pub struct Config {
    /// Light and dark color schemes and the active selection rule.
    pub theme: Theme,
    /// Defaults for new shells and terminal rendering.
    pub terminal: Terminal,
    /// Settings shared by the host and desktop.
    pub workspace: Workspace,

    shortcuts: Shortcuts,
    actions: BTreeMap<String, Action>,
    panels: BTreeMap<String, Panel>,
}

impl Config {
    /// Load an optional file and check the command bindings before the host uses it.
    ///
    /// # Errors
    /// Returns an error if reading, Lua evaluation or shortcut resolution fails.
    pub fn load_for_host(path: &Path) -> Result<Option<Self>> {
        let Some(source) = source::read_source(path)? else {
            return Ok(None);
        };

        let mut config = Self::parse(&source).map_err(|e| e.at(path.display().to_string()))?;
        config.take_shortcuts(|name| commands::Invocation::parse(name).map(|_| ()), |_| ())?;
        Ok(Some(config))
    }

    /// Evaluate Lua with resource limits and validate the returned settings tables.
    ///
    /// # Errors
    /// Returns an error for oversized input, Lua errors, invalid settings or conflicting action
    /// and panel names.
    pub fn parse(source: &str) -> Result<Self> {
        let (lua, settings) = lua::load(source)?;
        let table = lua::table(&settings)?;
        let mut config = Self::default();
        for (name, value) in lua::entries(table)? {
            let inner = lua::table(&value).map_err(|e| e.at(&name))?;
            match name.as_str() {
                "theme" => config.theme = Theme::parse(inner)?,
                "terminal" => config.terminal = Terminal::parse(inner)?,
                "workspace" => config.workspace = Workspace::parse(inner)?,
                "shortcuts" => config.shortcuts = Shortcuts::parse(inner)?,
                "actions" => config.register_actions(&lua, inner)?,
                "panels" => config.register_panels(&lua, inner)?,
                _ => return Err(Error::UnknownField("configuration", name)),
            }
        }

        if config
            .panels
            .values()
            .filter(|panel| panel.is_open())
            .count()
            > 1
        {
            return Err(Error::Constraint("Only one panel can open at startup"));
        }

        Ok(config)
    }

    fn has_command(&self, name: &str) -> bool {
        self.actions.contains_key(name) || self.panels.contains_key(name)
    }

    fn check_command_name(&self, name: &str) -> Result<()> {
        if name.trim().is_empty() || name.len() > 80 || !prompt::valid_input(name) {
            return Err(Error::InvalidName("command", name.to_owned()));
        }
        if commands::Invocation::parse(name).is_some() || ModeCommand::parse(name).is_some() {
            return Err(Error::Reserved(name.to_owned()));
        }
        if self.has_command(name) {
            return Err(Error::Duplicate(name.to_owned()));
        }

        Ok(())
    }

    fn register_actions(&mut self, lua: &Lua, table: &Table) -> Result<()> {
        for (name, value) in lua::entries(table)? {
            self.check_command_name(&name)?;

            let action = Action::parse(lua, value).map_err(|e| e.at(format!("action {name:?}")))?;
            self.actions.insert(name, action);
        }

        Ok(())
    }

    fn register_panels(&mut self, lua: &Lua, table: &Table) -> Result<()> {
        for (name, value) in lua::entries(table)? {
            self.check_command_name(&name)?;

            let panel = Panel::parse(lua, &value).map_err(|e| e.at(format!("panel {name:?}")))?;
            self.panels.insert(name, panel);
        }

        Ok(())
    }

    /// Return prompts in argument name order, with confirmation last.
    /// Unknown actions have no prompts.
    #[must_use]
    pub fn prompts(&self, name: &str) -> &[Prompt] {
        self.actions.get(name).map_or(&[], Action::prompts)
    }

    /// List user-defined action names in key order.
    pub fn actions(&self) -> impl Iterator<Item = &str> {
        self.actions.keys().map(String::as_str)
    }

    /// List action names followed by panel names for the command palette.
    pub fn desktop_commands(&self) -> impl Iterator<Item = &str> {
        self.actions().chain(self.panels.keys().map(String::as_str))
    }

    /// Consume the shortcut settings and resolve built-in and custom commands once.
    ///
    /// # Errors
    /// Returns an error for invalid keys, modes, conflicting shortcuts or missing commands. The
    /// settings remain consumed on failure.
    pub fn take_shortcuts<T: Clone>(
        &mut self,
        builtin: impl Fn(&str) -> Option<T>,
        custom: impl Fn(String) -> T,
    ) -> Result<Engine<T>> {
        Engine::try_new(mem::take(&mut self.shortcuts), |name| {
            builtin(name).or_else(|| self.has_command(name).then(|| custom(name.to_owned())))
        })
        .map_err(Error::Shortcut)
    }

    /// Run the named action with the supplied context and prompt answers. An action can return
    /// no effect.
    ///
    /// # Errors
    /// Returns an error for unknown actions, invalid arguments, Lua failures or invalid
    /// effects.
    pub fn run_action(
        &self,
        name: &str,
        context: ActionContext<'_>,
        arguments: BTreeMap<String, Argument>,
    ) -> Result<Option<Effect>> {
        let action = self
            .actions
            .get(name)
            .ok_or_else(|| Error::Unknown("action", name.to_owned()))?;

        action.run(context, arguments)
    }

    /// Get the requested width of a known panel.
    #[must_use]
    pub fn panel_width(&self, name: &str) -> Option<i32> {
        self.panels.get(name).map(Panel::width)
    }

    /// Get the one panel configured to open at startup, if any.
    #[must_use]
    pub fn initial_panel(&self) -> Option<&str> {
        self.panels
            .iter()
            .find_map(|(name, panel)| panel.is_open().then_some(name.as_str()))
    }

    /// Run the panel callback and validate the rows before display.
    ///
    /// # Errors
    /// Returns an error for an unknown panel, a Lua failure, invalid rows or a tree that
    /// exceeds the size or depth limits.
    pub fn render_panel<'panes>(
        &self,
        name: &str,
        host: &str,
        panes: impl IntoIterator<Item = &'panes Pane>,
    ) -> Result<Vec<Row>> {
        let definition = self
            .panels
            .get(name)
            .ok_or_else(|| Error::Unknown("panel", name.to_owned()))?;

        let rows = definition.render(host, panes)?;

        for row in &rows {
            if let Some(Target::Action(name)) = &row.target
                && !self.actions.contains_key(name)
                && commands::Invocation::parse(name).is_none()
            {
                return Err(Error::Unknown("action", name.clone()));
            }
        }

        Ok(rows)
    }
}

#[cfg(test)]
mod limits;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lua::Result;
    use crate::{ActivityGroup, SidebarPosition};

    #[test]
    fn action_and_panel_names_share_one_command_namespace() -> Result<()> {
        let actions = "actions = { Build = function() end }";
        let panels = "panels = { Logs = { render = function() return {} end, open = true } }";

        for fields in [
            format!("{actions}, {panels}"),
            format!("{panels}, {actions}"),
        ] {
            let config = Config::parse(&format!("return {{ {fields} }}"))?;
            assert!(config.desktop_commands().eq(["Build", "Logs"]));
            assert_eq!(config.initial_panel(), Some("Logs"));

            let duplicate = fields.replace("Logs", "Build");
            assert!(Config::parse(&format!("return {{ {duplicate} }}")).is_err());
        }

        Ok(())
    }

    #[test]
    fn actions_and_panels_cannot_shadow_shortcuts_or_commands() {
        for name in [
            "window.new",
            "terminal.scroll 2 lines",
            "mode.enter edit",
            "mode.exit",
            "mode.exit_all",
            " ",
            "invalid\\nname",
            "evil\u{202e}text",
        ] {
            for (kind, spec) in [
                ("actions", "function() end"),
                ("panels", "{ render = function() return {} end }"),
            ] {
                let source = format!("return {{ {kind} = {{ ['{name}'] = {spec} }} }}");
                let Some(error) = Config::parse(&source).err() else {
                    panic!("accepted {kind}.{name}");
                };

                assert!(
                    matches!(error, Error::Reserved(_) | Error::InvalidName("command", _)),
                    "{error}"
                );
            }
        }
    }

    #[test]
    fn sidebar_position_defaults_to_left_and_rejects_unknown_edges() -> Result<()> {
        assert_eq!(
            Config::default().workspace.sidebar_position,
            SidebarPosition::Left
        );

        let config = Config::parse(r#"return {workspace={sidebar_position="right"}}"#)?;
        assert_eq!(config.workspace.sidebar_position, SidebarPosition::Right);
        assert!(Config::parse(r#"return {workspace={sidebar_position="top"}}"#).is_err());
        Ok(())
    }

    #[test]
    fn fractional_sizes_check_bounds_before_rounding() -> Result<()> {
        let parse = |value| Config::parse(&format!("return {{terminal={{cell_width={value}}}}}"));
        assert_eq!(parse("1")?.terminal.cell_width, Some(1.));
        assert_eq!(parse("7.25")?.terminal.cell_width, Some(7.25));
        assert_eq!(parse("120")?.terminal.cell_width, Some(120.));

        for invalid in ["0.999999999", "120.00000001", "4294967297", "0/0", "1/0"] {
            assert!(parse(invalid).is_err(), "{invalid}");
        }

        Ok(())
    }

    #[test]
    fn undo_seconds_requires_a_bounded_integer() -> Result<()> {
        let parse =
            |value| Config::parse(&format!("return {{workspace={{undo_seconds={value}}}}}"));
        assert_eq!(Config::default().workspace.undo_seconds, 60);
        assert_eq!(parse("0")?.workspace.undo_seconds, 0);
        assert_eq!(parse("300")?.workspace.undo_seconds, 300);

        for invalid in ["-1", "301", "0.5", "'2'", "true"] {
            assert!(parse(invalid).is_err(), "{invalid}");
        }

        Ok(())
    }

    #[test]
    fn activity_preferences_check_group_and_event_names() -> Result<()> {
        let config = Config::parse(
            r#"return {workspace={activity_group="session", notification_states={done=false,blocked=true}}}"#,
        )?;
        assert_eq!(config.workspace.activity_group, ActivityGroup::Session);
        assert!(!config.workspace.notification_states["done"]);

        assert!(Config::parse(r#"return {workspace={activity_group="other"}}"#).is_err());
        assert!(Config::parse(r"return {workspace={notification_states={typo=true}}}").is_err());
        Ok(())
    }

    #[test]
    fn lua_config_evaluates_values_and_runs_actions_with_context() -> Result<()> {
        let config = Config::parse(
            r#"
            local size = 9
            local prefix = "pane="
            return {
                terminal = { font_size = size * 2 },
                workspace = { pane_headers = false },
                shortcuts = { bindings = { ["alt+a"] = "Print pane", ["alt+b"] = false } },
                actions = {
                    ["Print pane"] = function(ctx)
                        return { send = prefix .. ctx.pane .. "\r" }
                    end,
                },
            }
        "#,
        )?;

        assert_eq!(config.terminal.font_size, Some(18));
        assert_eq!(config.workspace.pane_headers, Some(false));
        assert_eq!(config.shortcuts.bindings["alt+b"], None);

        assert_eq!(
            config.run_action(
                "Print pane",
                ActionContext {
                    pane: Some("main"),
                    host: None
                },
                BTreeMap::new(),
            )?,
            Some(Effect::Send(b"pane=main\r".to_vec()))
        );

        Ok(())
    }

    #[test]
    fn command_arguments_require_contiguous_indexes() -> Result<()> {
        let parse = |items: &str| {
            Config::parse(&format!("return {{terminal={{startup_command={items}}}}}"))
        };

        let config = parse("{[2]='arg', [1]='program'}")?;
        let command = config.terminal.startup_command.unwrap();
        assert_eq!(command.executable(), "program");
        assert_eq!(command.arguments(), ["arg"]);
        for invalid in ["{}", "{''}", "{'   '}", r"{'prog', 'a\0b'}"] {
            assert!(parse(invalid).is_err(), "accepted {invalid}");
        }

        for index in [-1_i64, 0, 3, 129, 4_294_967_297] {
            let items = format!("{{'program', [{index}]='arg'}}");
            assert!(parse(&items).is_err(), "accepted index {index}");
        }

        Ok(())
    }

    #[test]
    fn invalid_properties_and_unbounded_code_return_errors() {
        assert!(Config::parse("return { terminal = { font_size = 99 } }").is_err());
        assert!(Config::parse("return { typo = {} }").is_err());
        assert!(Config::parse("while true do end").is_err());
    }
}
