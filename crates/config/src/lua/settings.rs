mod limits;

pub use limits::{HostTabLimit, SessionLimit, SessionTabLimit, TerminalLimit};

use super::{Error, Result, activity};
use crate::key::option::OptionKeyBehavior;
use crate::lua;
use crate::theme::{CursorEffect, CursorEffectMotion, CursorStyle, MAX_FONT_SIZE, MIN_FONT_SIZE};
use kade_protocol::api::block::Program;
use kade_protocol::api::session::{DEFAULT_UNDO_SECONDS, MAX_UNDO_SECONDS};
use kade_protocol::api::window::SplitPolicy;
use kade_protocol::terminal;
use mlua::{Table, Value};
use serde::de::DeserializeOwned;
use serde::de::value::{Error as ChoiceError, StrDeserializer};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

macro_rules! settings {
    ($name:ident, $section:literal, {
        $($(#[$attr:meta])* $vis:vis $field:ident: $ty:ty $(= $default:expr)? => $parse:expr,)*
    }) => {
        #[doc = concat!("Settings from the `", $section, "` table in Lua.")]
        #[derive(Clone, PartialEq, Serialize)]
        pub struct $name {
            $(
                #[doc = concat!("Lua setting `", $section, ".", stringify!($field), "`.")]
                $(#[$attr])* $vis $field: $ty,
            )*
        }

        impl Default for $name {
            fn default() -> Self {
                Self { $($field: settings!(@default $($default)?),)* }
            }
        }

        impl $name {
            pub(super) fn parse(input: &Table) -> Result<Self> {
                let mut settings = Self::default();
                for (key, value) in lua::entries(input)? {
                    match key.as_str() {
                        $(stringify!($field) => {
                            settings.$field = ($parse)(&value)
                                .map_err(|error| error.at(concat!($section, ".", stringify!($field))))?;
                        })*
                        _ => return Err(Error::UnknownField($section,key)),
                    }
                }

                Ok(settings)
            }
        }
    };

    (@default) => { Default::default() };
    (@default $value:expr) => { $value };
}

settings!(Terminal, "terminal", {
    pub initial_directory: Option<String> => directory,
    pub startup_command: Option<Program> => command,
    pub option_key: OptionKeyBehavior => choice,

    pub font_family: Option<String> => |v| family(v).map(Some),
    pub font_bold_family: Option<String> => |v| family(v).map(Some),
    pub font_italic_family: Option<String> => |v| family(v).map(Some),
    pub font_bold_italic_family: Option<String> => |v| family(v).map(Some),
    pub font_fallbacks: Vec<String> => fallbacks,
    pub ligatures: Option<bool> => flag,
    pub font_size: Option<i32> => font_size,

    pub line_height: Option<f32> => |v| number(v, 1., 120.),
    pub cell_width: Option<f32> => |v| number(v, 1., 120.),

    pub cursor_style: CursorStyle => choice,
    pub cursor_blink: bool => lua::boolean,
    pub cursor_effect: CursorEffect => choice,
    pub cursor_effect_motion: CursorEffectMotion => choice,

    pub padding_x: Option<f32> => |v| number(v, 0., 120.),
    pub padding_y: Option<f32> => |v| number(v, 0., 120.),
});

/// What to do when the last local pane closes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LastTabAction {
    /// Keep an empty tab.
    #[default]
    KeepEmpty,
    /// Start the default shell.
    NewTerminal,
    /// Close the local view.
    Close,
}

/// Source of the tab label when the user has not set an explicit name.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TabTitle {
    /// Choose from the available pane and program information.
    #[default]
    Automatic,
    /// Use the tab name.
    Name,
    /// Use the pane label.
    Pane,
    /// Prefer the running program.
    Program,
}

/// Edge of the window that contains the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SidebarPosition {
    /// Place the sidebar to the left of the panes.
    #[default]
    Left,
    /// Place the sidebar to the right of the panes.
    Right,
}

/// How to group activity in the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityGroup {
    /// Group by the attention each task needs.
    #[default]
    Priority,
    /// Keep tasks from the same session together.
    Session,
}

/// Location of the application icon on macOS.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MacIcon {
    /// Keep Kade in the Dock and app switcher.
    #[default]
    Dock,
    /// Keep Kade in the menu bar.
    MenuBar,
    /// Show both icons.
    Both,
}

/// When the desktop asks before closing hosted terminals or sessions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CloseConfirmation {
    /// Close as soon as the user requests it.
    Never,
    /// Ask when an affected terminal has a known foreground job.
    #[default]
    Automatic,
    /// Ask for every close.
    Always,
}

type States = BTreeMap<String, bool>;

settings!(Workspace, "workspace", {
    pub macos_icon: MacIcon => choice,
    pub macos_activity_badge: bool => lua::boolean,
    pub macos_script_launch: bool => lua::boolean,
    pub macos_remote_script_launch: bool => lua::boolean,
    pub toggle_visibility_shortcut: Option<String> => global_shortcut,
    pub quick_terminal_shortcut: Option<String> => global_shortcut,

    pub last_tab_action: LastTabAction => choice,
    pub tab_title: TabTitle => choice,
    pub report_interactions: bool => lua::boolean,
    pub focus_previous_on_exit: bool => lua::boolean,

    pub(super) auto_balance_splits: bool = true => lua::boolean,
    pub reveal_header_on_hover: bool => lua::boolean,
    pub compact: Option<bool> => flag,

    pub sidebar_open: Option<bool> => flag,
    pub sidebar_width: Option<i32> =>
        |v| lua::integer(v, Workspace::MIN_SIDEBAR_WIDTH, Workspace::MAX_SIDEBAR_WIDTH).map(Some),
    pub sidebar_position: SidebarPosition => choice,
    pub sidebar_swipe: bool = true => lua::boolean,

    pub pane_headers: Option<bool> => flag,
    pub pane_headers_when_sidebar_hidden: Option<bool> => flag,
    pub reveal_toolbar_on_hover: Option<bool> => flag,
    pub dim_unfocused: Option<bool> => flag,
    pub pane_focus_highlight: Option<bool> => flag,

    pub tab_icons: bool = true => lua::boolean,
    pub tab_indicators: bool = true => lua::boolean,
    pub inactive_content_opacity: Option<f32> => |v| number(v, 0., 1.),
    pub inactive_background_opacity: Option<f32> => |v| number(v, 0., 1.),

    pub focus_follows_mouse: bool => lua::boolean,
    pub copy_on_select: bool => lua::boolean,

    pub activity_group: ActivityGroup => choice,
    pub(super) activity_indicators: States => |v| states(v, activity::indicator_states),
    pub(super) activity_animations: States => |v| states(v, activity::indicator_states),
    pub(super) badge_states: States => |v| states(v, activity::indicator_states),

    pub program_notifications: Option<bool> => flag,
    pub notification_states: States => |v| states(v, activity::notification_states),
    pub notification_sounds: States => |v| states(v, activity::notification_states),

    pub restore_scrollback: bool => lua::boolean,
    pub close_confirmation: CloseConfirmation => choice,
    pub undo_seconds: u16 = DEFAULT_UNDO_SECONDS => |v| lua::integer(v, 0, MAX_UNDO_SECONDS),

    pub max_sessions: SessionLimit => SessionLimit::parse,
    pub max_tabs: HostTabLimit => HostTabLimit::parse,
    pub max_tabs_per_session: SessionTabLimit => SessionTabLimit::parse,
    pub max_terminals: TerminalLimit => TerminalLimit::parse,

    #[serde(skip_serializing)]
    pub client_control: BTreeMap<String, String> => clients,
});

impl Workspace {
    /// Minimum width of the docked sidebar in logical pixels.
    pub const MIN_SIDEBAR_WIDTH: i32 = 160;
    /// Maximum width of the docked sidebar in logical pixels.
    pub const MAX_SIDEBAR_WIDTH: i32 = 480;

    /// Apply the Lua setting to new splits and pane moves.
    #[must_use]
    pub const fn split_policy(&self) -> SplitPolicy {
        if self.auto_balance_splits {
            SplitPolicy::AutoBalance
        } else {
            SplitPolicy::AnchorOnly
        }
    }
}

fn choice<T: DeserializeOwned>(value: &Value) -> Result<T> {
    let name = lua::string(value)?;
    Ok(T::deserialize(StrDeserializer::<ChoiceError>::new(&name))?)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "GPUI stores the validated cell sizes and opacity settings at single precision"
)]
fn number(value: &Value, min: f64, max: f64) -> Result<Option<f32>> {
    let n = match value {
        Value::Number(value) => Some(*value),
        Value::Integer(value) => i32::try_from(*value).ok().map(f64::from),
        _ => return Err(Error::Type("number", value.type_name())),
    };
    let n = n
        .filter(|n| (min..=max).contains(n))
        .ok_or(Error::Number(min, max))?;

    Ok(Some(n as f32))
}

fn global_shortcut(value: &Value) -> Result<Option<String>> {
    use crate::key::{Chord, Key, Modifiers, media_code};

    let shortcut = lua::string(value)?;
    let expected = Error::Constraint("Use one keyboard shortcut with cmd, ctrl or alt");
    if let Ok(Chord {
        modifiers,
        key: Key::Logical(name),
    }) = Chord::raw(&shortcut)
        && modifiers.intersects(Modifiers::PLATFORM | Modifiers::CONTROL | Modifiers::ALT)
        && media_code(&name).is_none()
    {
        Ok(Some(shortcut))
    } else {
        Err(expected)
    }
}

fn directory(value: &Value) -> Result<Option<String>> {
    let path = lua::string(value)?;
    if !Path::new(&path).is_absolute() || path.chars().any(char::is_control) {
        return Err(Error::Constraint("Expected an absolute path"));
    }

    Ok(Some(path))
}

fn command(value: &Value) -> Result<Option<Program>> {
    let argv = lua::array(value, 128)?
        .iter()
        .map(lua::string)
        .collect::<Result<Vec<_>>>()?;

    let program = Program::try_from(argv)
        .map_err(|_| Error::Constraint("Expected a program and valid arguments"))?;
    if program.executable().trim().is_empty() {
        return Err(Error::Constraint("Expected a program name"));
    }
    Ok(Some(program))
}

fn flag(value: &Value) -> Result<Option<bool>> {
    lua::boolean(value).map(Some)
}

fn font_size(value: &Value) -> Result<Option<i32>> {
    let points = lua::integer(value, MIN_FONT_SIZE, MAX_FONT_SIZE)?;
    Ok(Some(i32::from(points)))
}

impl Terminal {
    /// Check whether a name is valid in the terminal font settings.
    #[must_use]
    pub fn valid_font_family(name: &str) -> bool {
        !name.trim().is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
    }
}

fn family(value: &Value) -> Result<String> {
    let name = lua::string(value)?;
    if !Terminal::valid_font_family(&name) {
        return Err(Error::Constraint("Invalid terminal font family"));
    }

    Ok(name)
}

fn fallbacks(value: &Value) -> Result<Vec<String>> {
    lua::array(value, 32)?.iter().map(family).collect()
}

fn clients(value: &Value) -> Result<BTreeMap<String, String>> {
    lua::entries(lua::table(value)?)?
        .into_iter()
        .map(|(host, value)| {
            let name = lua::string(&value)?;
            if host.is_empty() || !terminal::valid_name(&name) {
                return Err(Error::Constraint(
                    "Expected a host and a client name (1–64 letters, digits, - or _)",
                ));
            }

            Ok((host, name))
        })
        .collect()
}

fn states<I>(value: &Value, names: fn() -> I) -> Result<States>
where
    I: Iterator<Item = &'static str>,
{
    lua::entries(lua::table(value)?)?
        .into_iter()
        .map(|(name, value)| {
            if !names().any(|state| state == name) {
                return Err(Error::Unknown("state", name));
            }
            Ok((name, lua::boolean(&value)?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::Config;
    use crate::lua::Result;
    use kade_protocol::api::window::SplitPolicy;

    #[test]
    fn close_confirmation_accepts_the_three_desktop_modes() -> Result<()> {
        use super::CloseConfirmation::{Always, Automatic, Never};

        assert_eq!(Config::default().workspace.close_confirmation, Automatic);
        for (name, mode) in [
            ("never", Never),
            ("automatic", Automatic),
            ("always", Always),
        ] {
            let source = format!("return {{workspace={{close_confirmation={name:?}}}}}");
            assert_eq!(Config::parse(&source)?.workspace.close_confirmation, mode);
        }
        assert!(Config::parse("return {workspace={close_confirmation=true}}").is_err());
        assert!(Config::parse("return {workspace={close_confirmation='sometimes'}}").is_err());
        Ok(())
    }

    #[test]
    fn splits_balance_by_default_and_preserve_dividers_when_disabled() -> Result<()> {
        for (settings, policy) in [
            ("", SplitPolicy::AutoBalance),
            ("auto_balance_splits = true", SplitPolicy::AutoBalance),
            ("auto_balance_splits = false", SplitPolicy::AnchorOnly),
        ] {
            let config = Config::parse(&format!("return {{ workspace = {{ {settings} }} }}"))?;
            assert_eq!(config.workspace.split_policy(), policy, "{settings}");
        }

        Ok(())
    }

    #[test]
    fn terminal_notifications_have_no_indicator_or_animation() -> Result<()> {
        let parse = |field, name| {
            Config::parse(&format!(
                "return {{ workspace = {{ {field} = {{ {name} = true }} }} }}"
            ))
        };

        for field in ["activity_indicators", "activity_animations"] {
            parse(field, "done")?;
            assert!(parse(field, "notification").is_err(), "{field}");
        }

        for field in ["notification_states", "notification_sounds"] {
            parse(field, "notification")?;
            assert!(parse(field, "idle").is_err(), "{field}");
        }

        Ok(())
    }

    #[test]
    fn lua_accepts_all_option_key_choices() -> Result<()> {
        use crate::key::option::OptionKeyBehavior;

        let parse = |value: &str| {
            Config::parse(&format!(
                "return {{ terminal = {{ option_key = {value} }} }}"
            ))
        };
        assert_eq!(
            Config::default().terminal.option_key,
            OptionKeyBehavior::Automatic
        );
        for (choice, expected) in [
            ("'automatic'", OptionKeyBehavior::Automatic),
            ("'alt'", OptionKeyBehavior::Alt),
            ("'text'", OptionKeyBehavior::Text),
            ("'left_alt'", OptionKeyBehavior::LeftAlt),
            ("'right_alt'", OptionKeyBehavior::RightAlt),
        ] {
            assert_eq!(parse(choice)?.terminal.option_key, expected, "{choice}");
        }
        assert!(parse("'other'").is_err());
        assert!(parse("true").is_err());
        Ok(())
    }

    #[test]
    fn lua_rejects_out_of_range_font_sizes() -> Result<()> {
        let parse =
            |size| Config::parse(&format!("return {{ terminal = {{ font_size = {size} }} }}"));

        for points in [8, 40] {
            assert_eq!(parse(points)?.terminal.font_size, Some(points));
        }

        for points in [7, 41, 264] {
            assert!(parse(points).is_err(), "accepted {points} points");
        }

        Ok(())
    }
}
