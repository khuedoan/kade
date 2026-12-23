use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Result, bail, ensure};
use kade_config::{Config, Workspace, activity};
use kade_protocol::terminal::Activity;
use serde_json::{Value, json};

use super::{Input, Source, metrics_at_size};
use crate::resume::{PanePreferences, ViewPreferences};

pub(crate) fn inspect(mut args: impl Iterator<Item = String>) -> Result<()> {
    use anyhow::Context as _;

    const USAGE: &str = "Usage: kade-desktop config check|show [FILE]";

    let command = args.next().context(USAGE)?;
    let path = args.next();
    ensure!(
        args.next().is_none() && matches!(command.as_str(), "check" | "show"),
        USAGE
    );

    let input = if let Some(path) = path {
        Input {
            lua: Source::Lua(
                kade_config::read_source(Path::new(&path))?
                    .with_context(|| format!("File not found: {path}"))?,
            ),
            ..Input::default()
        }
    } else {
        Input::read(&kade_paths::config()?)?
    };
    let (config, _) = input.parse()?;

    let output = match command.as_str() {
        "check" => {
            println!(
                "{}",
                match (&input.lua, input.edits == super::Edits::default()) {
                    (Source::Defaults, true) => "No configuration file. Using defaults.",
                    (Source::Lua(_), true) => "Valid Lua configuration.",
                    (_, false) => "Valid desktop settings.",
                }
            );
            return Ok(());
        }
        "show" => settings(&config),
        _ => bail!(USAGE),
    };

    println!("{}", serde_json::to_string_pretty(&output)?);
    Ok(())
}

fn settings(config: &Config) -> Value {
    let defaults = ViewPreferences::default();
    let workspace = &config.workspace;
    let style = defaults.panes.configured(workspace);
    let padding = PanePreferences::PADDING;
    let metrics = metrics_at_size(&config.terminal, None);

    let states = |enabled: fn(&Workspace, Activity) -> bool| {
        activity::INDICATOR_STATES
            .into_iter()
            .map(|state| (activity::state_name(state), enabled(workspace, state)))
            .collect::<BTreeMap<_, _>>()
    };

    let notifications: BTreeMap<_, _> = activity::notification_states()
        .map(|state| (state, workspace.notification_enabled(state)))
        .collect();
    let sounds: BTreeMap<_, _> = activity::notification_states()
        .map(|state| (state, workspace.notification_sounds.get(state).copied()))
        .collect();

    let mut terminal = json!(config.terminal);
    if config.terminal.startup_command.is_none() {
        terminal["startup_command"] = json!([]);
    }
    terminal["font_family"] = json!(metrics.font.family.as_ref() as &str);
    terminal["font_size"] = json!(metrics.font_size);
    terminal["line_height"] = json!(metrics.line_height);
    terminal["cell_width"] = json!(metrics.cell_width);
    terminal["padding_x"] = json!(config.terminal.padding_x.unwrap_or(padding));
    terminal["padding_y"] = json!(config.terminal.padding_y.unwrap_or(padding));

    let mut resolved = json!(workspace);
    resolved["compact"] = json!(style.compact);
    resolved["sidebar_open"] = json!(workspace.sidebar_open.unwrap_or(defaults.sidebar_open));
    resolved["sidebar_width"] = json!(
        workspace
            .sidebar_width
            .unwrap_or(super::super::WORKSPACE_SIDEBAR_WIDTH)
    );
    resolved["pane_headers"] = json!(style.headers(workspace, true));
    resolved["pane_headers_when_sidebar_hidden"] = json!(style.collapsed_pane_headers);
    resolved["dim_unfocused"] = json!(style.dim_unfocused);

    resolved["activity_indicators"] = json!(states(Workspace::activity_indicator_visible));
    resolved["activity_animations"] = json!(states(Workspace::activity_indicator_animated));
    resolved["badge_states"] = json!(states(Workspace::counts_toward_badge));
    resolved["program_notifications"] = json!(
        workspace
            .program_notifications
            .unwrap_or(defaults.program_notifications)
    );
    resolved["notification_states"] = json!(notifications);
    resolved["notification_sounds"] = json!(sounds);
    resolved["client_control_count"] = json!(workspace.client_control.len());

    json!({
        "terminal": terminal,
        "workspace": resolved,
        "theme": {
            "mode": config.theme.mode(),
            "system_dark": config.theme.resolve(false),
            "system_light": config.theme.resolve(true),
        },
        "commands": config.desktop_commands().collect::<Vec<_>>(),
    })
}
