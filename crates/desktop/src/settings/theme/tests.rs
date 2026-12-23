use super::super::edit::Draft;
use super::super::{Input, Source};
use super::{Appearance, NamedTheme};
use anyhow::{Context as _, Result};
use kade_config::theme::Theme;
use plist::{Dictionary, Value};
use std::fs;
use std::path::Path;

#[test]
fn imports_ghostty_colors_and_reuses_them_without_the_file() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("My palette");
    fs::write(
        &path,
        "\u{feff}# Ghostty colors\r\n\
         background = #112233\n\
         foreground = aabbcc\n\
         cursor-color = #334455\n\
         selection-background = #445566\n\
         selection-foreground = #ffffff\n\
         palette = 0xf=#1278ab\n\
         palette = 255=565656\n\
         config-file = missing-file\n\
         command = $(touch never-runs)\n",
    )?;
    let lua = "return { theme = { dark = { palette = { [2] = '#667788' } } } }";
    fs::write(dir.path().join("config.lua"), lua)?;
    let input = Input::read(dir.path())?;
    let original = input.parse()?.0.theme;
    let draft = Draft::try_new(&Source::Lua(lua.to_owned()), input.edits)?;
    let theme = NamedTheme::read(&path, Appearance::Dark)?;
    assert_eq!(theme.name.as_str(), "My palette");

    let mut preview = original.scheme(Appearance::Dark).terminal.clone();
    theme.preview(&mut preview);
    assert_eq!(preview.background, 0x11_22_33);
    assert_eq!(preview.foreground, 0xaa_bb_cc);
    assert_eq!(preview.cursor, 0x33_44_55);
    assert_eq!(preview.selection_background, 0x44_55_66);
    assert_eq!(preview.selection_foreground, 0xff_ff_ff);
    assert_eq!(preview.palette[&15], 0x12_78_ab);
    assert_eq!(preview.palette[&255], 0x56_56_56);
    assert_eq!(preview.palette[&2], 0x66_77_88);
    assert!(!dir.path().join("desktop-settings.json").exists());

    let mut edits = draft.edits;
    edits.apply_theme(Appearance::Dark, &theme)?;
    edits.save(dir.path(), &draft.saved)?;
    fs::remove_file(path)?;

    let input = Input::read(dir.path())?;
    let (config, _) = input.parse()?;
    assert_eq!(config.theme.scheme(Appearance::Dark).terminal, preview);
    assert_eq!(
        config.theme.scheme(Appearance::Light).terminal,
        original.scheme(Appearance::Light).terminal
    );
    let mut edits = input.edits.clone();
    let (name, palette) = input
        .edits
        .themes()
        .first_key_value()
        .context("saved theme")?;
    assert_eq!(name.as_str(), "My palette");
    edits.apply_theme(
        Appearance::Light,
        &NamedTheme {
            name: name.clone(),
            palette: palette.clone(),
        },
    )?;
    edits.save(dir.path(), &input.edits)?;

    let (config, _) = Input::read(dir.path())?.parse()?;
    assert_eq!(config.theme.scheme(Appearance::Dark).terminal, preview);
    assert_eq!(
        config.theme.scheme(Appearance::Light).terminal.background,
        0x11_22_33
    );
    assert_eq!(config.theme.selection(), original.selection());
    assert_eq!(fs::read_to_string(dir.path().join("config.lua"))?, lua);
    Ok(())
}

#[test]
fn imports_xml_and_binary_iterm_presets_with_appearance_variants() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for binary in [false, true] {
        let path = dir.path().join("Dual.ITermColors");
        let mut entry = preset_color(0.5, 0.25, 1.);
        entry.insert("Color Space".into(), "sRGB".into());
        entry.insert("Alpha Component".into(), 0.5.into());
        let mut p3 = preset_color(0.75, 0.25, 0.5);
        p3.insert("Color Space".into(), "P3".into());
        let preset = Value::Dictionary(Dictionary::from_iter([
            ("Background Color", Value::Dictionary(entry)),
            (
                "Background Color (Dark)",
                Value::Dictionary(preset_color(0., 0., 0.)),
            ),
            ("Ansi 8 Color (Light)", Value::Dictionary(p3)),
            (
                "Selected Text Color",
                Value::Dictionary(preset_color(1., 1., 1.)),
            ),
            ("Use Selected Text Color", Value::Boolean(true)),
        ]));
        if binary {
            preset.to_file_binary(&path)?;
        } else {
            preset.to_file_xml(&path)?;
        }

        let dark = NamedTheme::read(&path, Appearance::Dark)?;
        let light = NamedTheme::read(&path, Appearance::Light)?;
        assert_eq!(dark.name.as_str(), "Dual (Dark)");
        assert_eq!(light.name.as_str(), "Dual (Light)");
        let theme = Theme::default();
        let mut colors = theme.scheme(Appearance::Dark).terminal.clone();
        dark.preview(&mut colors);
        assert_eq!(colors.background, 0);
        assert_eq!(colors.selection_foreground, 0xff_ff_ff);
        assert_eq!(
            colors.palette[&8],
            theme.scheme(Appearance::Dark).terminal.palette[&8]
        );
        light.preview(&mut colors);
        assert_eq!(colors.background, 0x80_40_ff);
        assert_eq!(colors.palette[&8], 0xd0_31_81);
    }
    Ok(())
}

#[test]
fn rejects_invalid_files_with_a_reason() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Broken");
    for (input, message) in [
        ("background = 12345", "Ghostty line 1"),
        (
            "background = #000000\npalette = 256=#ffffff",
            "index from 0 to 255",
        ),
        ("palette = 0", "palette entry"),
        ("not a Ghostty entry", "key = value"),
        ("font-family = monospace", "No supported terminal colors"),
    ] {
        fs::write(&path, input)?;
        reject(&path, message);
    }
    fs::write(&path, [0xff])?;
    reject(&path, "UTF-8");
    fs::write(&path, vec![b' '; 128 * 1024 + 1])?;
    reject(&path, "128 KiB");
    reject(dir.path(), "regular theme file");

    let path = dir.path().join("Broken.itermcolors");
    fs::write(&path, "<?xml version=\"1.0\"?><plist><dict>")?;
    reject(&path, "Invalid iTerm2 preset");
    fs::write(
        &path,
        "<plist><dict></dict></plist><plist><dict></dict></plist>",
    )?;
    reject(&path, "Invalid iTerm2 preset");
    fs::write(
        &path,
        format!(
            "<plist>{}{}{}</plist>",
            "<array>".repeat(12),
            "<true/>",
            "</array>".repeat(12)
        ),
    )?;
    reject(&path, "too complex");
    for (value, message) in [
        (Dictionary::new(), "Missing Red Component"),
        (
            preset_color(f64::NAN, 0., 0.),
            "Red Component must be from 0 to 1",
        ),
        (
            preset_color(0., -0.1, 0.),
            "Green Component must be from 0 to 1",
        ),
    ] {
        Value::Dictionary(Dictionary::from_iter([(
            "Background Color",
            Value::Dictionary(value),
        )]))
        .to_file_binary(&path)?;
        reject(&path, message);
    }
    Ok(())
}

fn reject(path: &Path, message: &str) {
    let Err(error) = NamedTheme::read(path, Appearance::Dark) else {
        panic!("Expected import to fail with {message:?}");
    };
    assert!(format!("{error:#}").contains(message), "{error:#}");
}

fn preset_color(red: f64, green: f64, blue: f64) -> Dictionary {
    Dictionary::from_iter([
        ("Red Component", Value::Real(red)),
        ("Green Component", Value::Real(green)),
        ("Blue Component", Value::Real(blue)),
    ])
}
