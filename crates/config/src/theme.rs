//! Desktop and terminal appearance.

mod contrast;
#[cfg(feature = "lua")]
mod load;

pub use contrast::{faint, program_header, readable, readable_accent};
use std::collections::BTreeMap;

/// Smallest supported terminal font size in points.
pub const MIN_FONT_SIZE: u8 = 8;
/// Largest supported terminal font size in points.
pub const MAX_FONT_SIZE: u8 = 40;

/// Shape to draw when the program has not requested another cursor.
#[derive(Default, Debug, PartialEq, Eq, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorStyle {
    /// Draw a line under the cell.
    Underline,
    /// Draw a vertical line.
    #[default]
    Bar,
    /// Fill the cell.
    Block,
}

/// Decoration for the active terminal cursor.
#[derive(Default, Debug, PartialEq, Eq, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorEffect {
    /// Use the standard cursor.
    #[default]
    Off,
    /// Fade echoes at recent cursor positions.
    Trail,
    /// Draw a short ribbon in the direction of travel.
    Sweep,
    /// Draw a tapered series of lights behind the cursor.
    Comet,
    /// Add a steady halo in the cursor color.
    Glow,
    /// Add a warm halo that brightens on movement.
    Blaze,
    /// Add a two-color gradient around the cursor.
    Gradient,
    /// Change the cursor hue with its position.
    Rainbow,
}

/// Motion preference for the cursor decoration.
#[derive(Default, Debug, PartialEq, Eq, Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorEffectMotion {
    /// Animate the effect when the platform permits motion.
    #[default]
    Animated,
    /// Draw the stationary form of the effect.
    Static,
}

/// Desktop colors as packed RGB values. Sidebar overrides are optional.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Ui {
    /// Window background.
    pub canvas: u32,
    /// Background behind window controls.
    pub chrome: u32,
    /// Background of raised controls and panels.
    pub surface: u32,
    /// Selected item background.
    pub selection: u32,
    /// Borders and separators.
    pub edge: u32,
    /// Focus indicator.
    pub focus: u32,

    /// Primary text.
    pub text: u32,
    /// Headings and titles.
    pub title: u32,
    /// Secondary text.
    pub muted: u32,

    /// Override for primary text in the sidebar.
    pub sidebar_text: Option<u32>,
    /// Override for sidebar headings.
    pub sidebar_title: Option<u32>,
    /// Override for secondary text in the sidebar.
    pub sidebar_muted: Option<u32>,

    /// Highlighted actions and links.
    pub accent: u32,
    /// Caution indicators.
    pub warning: u32,
    /// Failure indicators.
    pub error: u32,
    /// Success indicators.
    pub success: u32,
    /// Color to blend over the window behind a dialog.
    pub overlay: u32,
}

/// Default dark colors.
pub const DARK: Ui = Ui {
    canvas: 0x17_17_17,
    chrome: 0x12_12_12,
    surface: 0x26_26_26,
    selection: 0x39_39_39,
    edge: 0x30_30_30,
    focus: 0x45_45_45,

    text: 0xcc_ca_c6,
    title: 0xe1_df_dc,
    muted: 0x9e_9c_99,

    sidebar_text: None,
    sidebar_title: None,
    sidebar_muted: None,

    accent: 0xf2_9b_73,
    warning: 0xda_be_8b,
    error: 0xe5_85_79,
    success: 0xa7_bd_90,
    overlay: 0x08_08_08,
};

/// Default light colors.
pub const LIGHT: Ui = Ui {
    canvas: 0xff_ff_ff,
    chrome: 0xf6_f6_f5,
    selection: 0xe0_df_dd,
    edge: 0xe1_e0_de,
    focus: 0xc4_c2_bf,

    text: 0x38_37_34,
    title: 0x20_1f_1d,
    muted: 0x6c_6a_65,

    overlay: 0x35_34_31,
    surface: 0xff_ff_ff,
    sidebar_text: None,
    sidebar_title: None,
    sidebar_muted: None,
    accent: 0x14_5e_ab,
    warning: 0x8b_57_08,
    error: 0xb8_27_38,
    success: 0x32_73_21,
};

/// The first 16 terminal palette entries in the default dark scheme.
pub const DARK_ANSI: [u32; 16] = [
    0x20_20_20,
    DARK.error,
    DARK.success,
    DARK.warning,
    0x75_a6_d8,
    0xc4_9c_ba,
    0x8d_bc_ba,
    DARK.text,
    0x79_78_75,
    0xf3_9c_92,
    0xbc_d2_a4,
    0xec_d0_9c,
    0x9a_c7_f4,
    0xdb_b2_d1,
    0xa2_cf_cd,
    0xf4_f2_ee,
];

const LIGHT_ANSI: [u32; 16] = [
    0x19_1b_20,
    LIGHT.error,
    LIGHT.success,
    LIGHT.warning,
    LIGHT.accent,
    0x85_33_a9,
    0x00_69_78,
    0xb5_ba_c5,
    0x62_69_77,
    0xd1_2b_40,
    0x3c_80_2e,
    0x9b_67_00,
    0x00_6d_cc,
    0x95_46_b5,
    0x04_79_89,
    0xff_ff_ff,
];

/// Terminal rendering defaults and indexed palette overrides.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct TerminalColors {
    /// Whether the active scheme uses a light background.
    pub light: bool,
    /// Whether to adjust contrast for legibility.
    pub auto_contrast: bool,
    /// Match program text to the closest entry in this theme's terminal palette.
    pub force_palette_for_text: bool,
    /// Default text color.
    pub foreground: u32,
    /// Default cell background.
    pub background: u32,
    /// Cursor color.
    pub cursor: u32,
    /// Text color in the selection.
    pub selection_foreground: u32,
    /// Background of selected cells.
    pub selection_background: u32,
    /// Colors indexed by terminal palette number.
    pub palette: BTreeMap<u8, u32>,
}

/// A matched set of desktop and terminal colors.
#[derive(Clone, serde::Serialize)]
pub struct Scheme {
    /// Colors for desktop controls.
    pub ui: Ui,
    /// Colors for terminal cells.
    pub terminal: TerminalColors,
}

/// The two editable color schemes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    /// The dark color scheme.
    Dark,
    /// The light color scheme.
    Light,
}

/// How the desktop chooses a color scheme.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    /// Follow the operating system appearance.
    System,
    /// Always use the dark scheme.
    Dark,
    /// Always use the light scheme.
    Light,
}

impl ThemeMode {
    /// The spelling in configuration files.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }
}

impl Scheme {
    fn new(appearance: Appearance) -> Self {
        let (ui, ansi, selection) = match appearance {
            Appearance::Light => (LIGHT, LIGHT_ANSI, 0xc1_dc_fe),
            Appearance::Dark => (DARK, DARK_ANSI, 0x45_41_3e),
        };
        let light = matches!(appearance, Appearance::Light);

        Self {
            ui,
            terminal: TerminalColors {
                light,
                auto_contrast: false,
                force_palette_for_text: false,
                foreground: ui.text,
                background: ui.canvas,
                cursor: if light { ui.accent } else { 0xf0_80_59 },
                selection_foreground: ui.text,
                selection_background: selection,
                palette: (0..).zip(ansi).collect(),
            },
        }
    }
}

impl Default for TerminalColors {
    fn default() -> Self {
        Scheme::new(Appearance::Dark).terminal
    }
}

/// Both color schemes and the rule for selecting one.
#[derive(Clone)]
pub struct Theme {
    light: Scheme,
    dark: Scheme,
    mode: ThemeMode,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            dark: Scheme::new(Appearance::Dark),
            light: Scheme::new(Appearance::Light),
            mode: ThemeMode::Dark,
        }
    }
}

impl Theme {
    /// The spelling of the configured mode in Lua.
    #[must_use]
    pub const fn mode(&self) -> &'static str {
        self.mode.name()
    }

    /// The current rule for selecting a scheme.
    #[must_use]
    pub const fn selection(&self) -> ThemeMode {
        self.mode
    }

    /// Change the rule for selecting a scheme.
    pub const fn set_mode(&mut self, mode: ThemeMode) {
        self.mode = mode;
    }

    /// Get one named scheme irrespective of the current mode.
    #[must_use]
    pub const fn scheme(&self, appearance: Appearance) -> &Scheme {
        match appearance {
            Appearance::Dark => &self.dark,
            Appearance::Light => &self.light,
        }
    }

    /// Edit one named scheme irrespective of the current mode.
    pub const fn scheme_mut(&mut self, appearance: Appearance) -> &mut Scheme {
        match appearance {
            Appearance::Dark => &mut self.dark,
            Appearance::Light => &mut self.light,
        }
    }

    /// Choose a scheme. Only system mode uses the operating system preference.
    #[must_use]
    pub const fn resolve(&self, system_light: bool) -> &Scheme {
        match self.mode {
            ThemeMode::Light => &self.light,
            ThemeMode::System if system_light => &self.light,
            ThemeMode::Dark | ThemeMode::System => &self.dark,
        }
    }
}
