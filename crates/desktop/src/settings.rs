mod edit;
mod inspect;
mod theme;
mod view;
mod watch;
pub(crate) use self::inspect::inspect;
pub(crate) use self::view::open_settings;

use crate::actions::PendingAction;
use crate::activity::ActivityPanel;
use crate::blocks::terminal;
use crate::resume::PanePreferences;
use crate::sidebar::filter::Choice;
use crate::theme::Ui;
use crate::workspace::WorkspaceView;
use crate::{components, layout, platform};
use kade_config::commands::Invocation;
use kade_config::theme::{MAX_FONT_SIZE, MIN_FONT_SIZE, TerminalColors, Theme};
use std::fs;
use std::path::Path;
use std::sync::Arc;

use anyhow::Result;
use gpui::{App, Context, FontFallbacks, FontFeatures, Global, Window};
use kade_config::{ActionContext, Config, Effect};

use self::edit::Edits;
use super::actions::shortcuts::Shortcuts;
use super::window::Desktop;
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

#[derive(Clone, Default, PartialEq, Eq)]
struct Input {
    lua: Source,
    edits: Edits,
}

impl Input {
    fn read(dir: &Path) -> Result<Self> {
        Ok(Self {
            lua: Source::read(dir)?,
            edits: Edits::read(dir)?,
        })
    }

    fn parse(&self) -> Result<(Config, Shortcuts)> {
        let (mut config, shortcuts) = parse_source(&self.lua)?;
        self.edits.validate()?;
        self.edits
            .apply_appearance(&mut config.theme, &mut config.terminal);
        if let Some(behavior) = self.edits.option_key {
            config.terminal.option_key = behavior;
        }
        if let Some(mode) = self.edits.close_confirmation {
            config.workspace.close_confirmation = mode;
        }
        let shortcuts = self.edits.apply_shortcuts(shortcuts)?;
        Ok((config, shortcuts))
    }
}

struct Prepared {
    theme: Theme,
    workspace: kade_config::Workspace,
    terminal: kade_config::Terminal,
    shortcuts: Shortcuts,

    script: Option<String>,
    initial_panel: Option<String>,
}

impl Default for Prepared {
    fn default() -> Self {
        prepare(&Input::default()).expect("valid default configuration")
    }
}

impl Prepared {
    fn for_view(&self) -> Result<(Config, Shortcuts)> {
        let mut config = match &self.script {
            Some(script) => Config::parse(script)?,
            None => Config::default(),
        };

        config.theme = self.theme.clone();
        config.workspace = self.workspace.clone();
        config.terminal = self.terminal.clone();

        Ok((config, self.shortcuts.clone()))
    }
}

#[derive(Default)]
struct Loaded {
    watch: Option<watch::Watch>,
    valid: Prepared,
    error: Option<String>,
}

impl Global for Loaded {}

impl Loaded {
    fn replace(&mut self, result: Result<Prepared, String>) {
        match result {
            Ok(prepared) => {
                self.valid = prepared;
                self.error = None;
            }
            Err(error) => {
                tracing::warn!(
                    event = "invalid_config",
                    "Cannot load desktop configuration"
                );
                self.error = Some(error);
            }
        }
    }
}

fn validate(input: Result<Input, String>) -> Result<Prepared, String> {
    prepare(&input?).map_err(|error| format!("{error:#}"))
}

fn prepare(input: &Input) -> Result<Prepared> {
    let (config, shortcuts) = input.parse()?;
    let script = match &input.lua {
        Source::Lua(source) if config.desktop_commands().next().is_some() => Some(source.clone()),
        _ => None,
    };

    Ok(Prepared {
        initial_panel: config.initial_panel().map(str::to_owned),
        theme: config.theme,
        workspace: config.workspace,
        terminal: config.terminal,
        shortcuts,
        script,
    })
}

#[cfg(feature = "scene")]
pub(crate) fn prepare_scene(cx: &mut App, lua: Option<&str>) -> Result<()> {
    let mut settings = Loaded::default();
    if let Some(lua) = lua {
        let prepared = prepare(&Input {
            lua: Source::Lua(lua.to_owned()),
            ..Input::default()
        })?;
        settings.replace(Ok(prepared));
    }

    cx.set_global(settings);
    Ok(())
}

pub(crate) fn open_config(cx: &App) -> Result<()> {
    let dir = kade_paths::config()?;
    let path = dir.join("config.lua");
    if path.try_exists()? {
        cx.open_with_system(&path);
    } else {
        fs::create_dir_all(&dir)?;
        cx.reveal_path(&dir);
    }

    Ok(())
}

pub(crate) fn reload(cx: &App) {
    if let Some(watch) = &cx.global::<Loaded>().watch {
        watch.reload();
    }
}

fn read_settings() -> Result<Input, String> {
    kade_paths::config()
        .map_err(anyhow::Error::from)
        .and_then(|dir| Input::read(&dir))
        .map_err(|error| format!("{error:#}"))
}

fn apply_settings(result: Result<Prepared, String>, cx: &mut App) {
    #[cfg(target_os = "macos")]
    let result = result.and_then(|prepared| {
        platform::macos::configure(cx, &prepared.workspace, &prepared.shortcuts)
            .map(|()| prepared)
            .map_err(|error| format!("{error:#}"))
    });
    cx.global_mut::<Loaded>().replace(result);
}

pub(crate) fn watch(cx: &mut App) {
    let initial = read_settings();
    cx.set_global(Loaded::default());
    apply_settings(validate(initial.clone()), cx);
    #[cfg(target_os = "macos")]
    if startup_error(cx).is_some() {
        platform::macos::set_menus(cx, &Shortcuts::default());
    }
    if !cfg!(any(target_os = "ios", target_os = "android")) {
        cx.global_mut::<Loaded>().watch = Some(watch::Watch::start(cx, initial));
    }
}

pub(crate) fn load(cx: &mut Context<Desktop>) -> (Config, Shortcuts) {
    let mut had_error = cx.global::<Loaded>().error.is_some();
    cx.observe_global::<Loaded>(move |app, cx| {
        let settings = cx.global::<Loaded>();
        if let Some(error) = &settings.error {
            had_error = true;
            let message = if app.settings.config.workspace.client_control.is_empty() {
                format!("Kept previous settings. {error}")
            } else {
                format!("Client control paused. {error}")
            };
            app.stop_client_control(cx);
            app.feedback.show(message, cx);
            return;
        }

        let (config, shortcuts) = match settings.valid.for_view() {
            Ok(parsed) => parsed,
            Err(error) => {
                had_error = true;
                app.stop_client_control(cx);
                app.feedback
                    .show(format!("Kept previous settings. {error:#}"), cx);
                return;
            }
        };

        app.reload_sidebar(&config.workspace, cx);
        if app.settings.config.workspace.activity_group != config.workspace.activity_group {
            let group = Choice::Group(config.workspace.activity_group);
            app.machines
                .choose_sidebar_option(&mut app.sidebar, group, cx);
        }

        if app.settings.config.workspace.sidebar_open != config.workspace.sidebar_open {
            app.sidebar.set_tabs_open(
                config
                    .workspace
                    .sidebar_open
                    .unwrap_or_else(|| app.workspace.preferences().sidebar_open),
            );
        }

        if app
            .overlay
            .palette
            .as_ref()
            .is_some_and(|palette| palette.pending_action().is_some())
        {
            app.overlay
                .dismiss_palette(&mut app.workspace, &mut app.input);
        }
        app.panel
            .reload_panel(&app.settings, &app.machines, &config, cx);

        if app.settings.config.terminal.font_size != config.terminal.font_size {
            app.settings.terminal_metrics = metrics_at_size(&config.terminal, None);
        } else if app.settings.config.terminal != config.terminal {
            app.settings.terminal_metrics = metrics_at_size(
                &config.terminal,
                Some(zoom_step(app.settings.terminal_metrics.font_size)),
            );
        }

        app.settings.config = config;
        platform::refresh_badge(cx);
        app.configure_client_control(cx);
        app.input.shortcuts = shortcuts;
        app.workspace.update_colors(&app.settings);
        app.settings
            .apply_config_preferences(&app.workspace, &mut app.activity);

        if had_error {
            had_error = false;
            app.feedback.show("Configuration reloaded", cx);
        } else {
            cx.notify();
        }
    })
    .detach();

    cx.global::<Loaded>().valid.for_view().unwrap_or_default()
}

pub(crate) fn initial_panel(cx: &App) -> Option<String> {
    cx.global::<Loaded>().valid.initial_panel.clone()
}

pub(crate) fn startup_error(cx: &App) -> Option<String> {
    cx.global::<Loaded>()
        .error
        .as_ref()
        .map(|error| format!("Cannot load configuration. Copy sharing is off. {error}"))
}

#[cfg(target_os = "macos")]
pub(crate) fn script_launch(cx: &App) -> Result<&kade_config::Workspace> {
    let loaded = cx.global::<Loaded>();
    anyhow::ensure!(
        loaded.error.is_none(),
        "Fix the Kade configuration before using AppleScript project launches"
    );
    Ok(&loaded.valid.workspace)
}

pub(crate) fn parse_lua(source: &str) -> Result<(Config, Shortcuts)> {
    let mut config = Config::parse(source)?;
    let shortcuts = config.take_shortcuts(command_from_id, Command::CustomAction)?;
    Ok((config, shortcuts))
}

pub(crate) fn command_from_id(id: &str) -> Option<Command> {
    Invocation::parse(id).map(Command::from)
}

impl PanePreferences {
    fn configured(self, workspace: &kade_config::Workspace) -> Self {
        Self {
            collapsed_pane_headers: workspace
                .pane_headers_when_sidebar_hidden
                .or(workspace.pane_headers)
                .unwrap_or(self.collapsed_pane_headers),
            compact: workspace.compact.unwrap_or(self.compact),
            dim_unfocused: workspace.dim_unfocused.unwrap_or(self.dim_unfocused),
        }
    }

    pub(crate) const PADDING: f32 = 8.;

    pub(crate) fn headers(self, workspace: &kade_config::Workspace, sidebar: bool) -> bool {
        if sidebar {
            workspace.pane_headers.unwrap_or(!self.compact)
        } else {
            self.collapsed_pane_headers
        }
    }
}

fn metrics_at_size(terminal: &kade_config::Terminal, zoom: Option<i32>) -> components::Metrics {
    use crate::blocks::terminal::FontSize;

    let base = terminal.font_size.map_or_default(FontSize::from_points);
    let size = zoom.map_or(base, FontSize::from_points);
    let scale = f32::from(size.points()) / f32::from(base.points());
    let mut metrics = terminal::font_metrics(size);

    if cfg!(target_os = "macos")
        && base == FontSize::DEFAULT
        && size == base
        && terminal.font_size.is_none()
        && terminal.font_family.is_none()
    {
        metrics.font_size = 11.75;
    }

    metrics.cursor_style = terminal.cursor_style;
    metrics.cursor_blink = terminal.cursor_blink;

    if let Some(family) = &terminal.font_family {
        metrics.font.family = family.clone().into();
    }
    metrics.font_bold_family = terminal.font_bold_family.clone().map(Into::into);
    metrics.font_italic_family = terminal.font_italic_family.clone().map(Into::into);
    metrics.font_bold_italic_family = terminal.font_bold_italic_family.clone().map(Into::into);

    if !terminal.font_fallbacks.is_empty() {
        metrics.font.fallbacks = Some(FontFallbacks::from_fonts(terminal.font_fallbacks.clone()));
    }

    if let Some(enabled) = terminal.ligatures {
        let features = ["calt", "liga", "clig"]
            .into_iter()
            .map(|tag| (tag.to_owned(), u32::from(enabled)))
            .collect();
        metrics.font.features = FontFeatures(Arc::new(features));
    }

    let scaled = |value: f32| (value * scale).clamp(1., 120.);
    metrics.cell_width = terminal.cell_width.map_or(metrics.cell_width, scaled);
    metrics.line_height = terminal.line_height.map_or(metrics.line_height, scaled);

    metrics
}

fn zoom_step(size: f32) -> i32 {
    layout::whole_units(size.round())
}

fn adjusted_size(current: f32, step: i32) -> Option<i32> {
    (step != 0).then(|| {
        zoom_step(current)
            .saturating_add(step)
            .clamp(i32::from(MIN_FONT_SIZE), i32::from(MAX_FONT_SIZE))
    })
}

pub(crate) fn system_light(w: &Window) -> bool {
    matches!(
        w.appearance(),
        gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight
    )
}

/// The configuration and appearance of one window.
pub(crate) struct Settings {
    pub(crate) config: Config,
    pub(crate) system_light: bool,
    pub(crate) terminal_metrics: components::Metrics,
    pub(crate) pane_style: PanePreferences,
}

impl Settings {
    pub(crate) const fn terminal_colors(&self) -> &TerminalColors {
        &self.config.theme.resolve(self.system_light).terminal
    }

    pub(crate) fn new(config: Config, w: &Window) -> Self {
        Self {
            system_light: system_light(w),
            terminal_metrics: metrics_at_size(&config.terminal, None),
            pane_style: PanePreferences::default(),
            config,
        }
    }

    pub(crate) fn apply_config_preferences(
        &mut self,
        workspace: &WorkspaceView,
        activity: &mut ActivityPanel,
    ) {
        let configured = &self.config.workspace;
        self.pane_style = workspace.preferences().panes.configured(configured);
        activity.group_by(configured.activity_group);
    }

    pub(crate) const fn ui(&self) -> Ui {
        self.config.theme.resolve(self.system_light).ui
    }

    pub(crate) fn adjust_font(&mut self, step: i32) {
        self.terminal_metrics = metrics_at_size(
            &self.config.terminal,
            adjusted_size(self.terminal_metrics.font_size, step),
        );
    }
}

impl Desktop {
    pub(crate) fn execute_action(
        &mut self,
        action: PendingAction,
        w: &Window,
        cx: &mut Context<Self>,
    ) {
        let name = &action.name;
        let pane = self
            .workspace
            .active_tab_in_scope()
            .then(|| {
                self.workspace
                    .panes()
                    .get(&self.workspace.layout().focused()?)
            })
            .flatten()
            .map(|pane| pane.resource.clone());
        let host = self.workspace.host_display_name();

        let result = self.settings.config.run_action(
            name,
            ActionContext {
                pane: pane.as_deref(),
                host: Some(&host),
            },
            action.args,
        );
        self.panel.invalidate();

        let error = match result {
            Ok(Some(Effect::Send(_))) if pane.is_none() => {
                "Open a terminal before sending input.".to_owned()
            }
            Ok(Some(Effect::Send(bytes))) => {
                if self.workspace.send_text_bytes(&self.settings, bytes, cx) {
                    return;
                }

                "The terminal cannot receive input.".to_owned()
            }
            Ok(Some(Effect::Command(command))) => {
                if let Some(command) = command_from_id(&command) {
                    self.run(&command, w, cx);
                    return;
                }

                format!("Unknown command {command:?}")
            }
            Ok(None) => return,
            Err(error) => error.to_string(),
        };

        self.feedback.show(format!("{name}: {error}"), cx);
    }
}

#[cfg(test)]
mod tests;
