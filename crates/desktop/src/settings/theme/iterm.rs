use super::{ColorSlot, Palette, Rgb};
use anyhow::{Context as _, Result, bail, ensure};
use kade_config::theme::Appearance;
use plist::stream::{BinaryReader, Event, OwnedEvent, XmlReader};
use plist::{Dictionary, Value};
use std::io::Cursor;

pub(super) struct Preset {
    pub(super) colors: Palette,
    pub(super) has_variants: bool,
}

pub(super) fn parse(bytes: &[u8], appearance: Appearance) -> Result<Preset> {
    let value = if bytes.starts_with(b"bplist00") {
        read(BinaryReader::new(Cursor::new(bytes)))
    } else {
        read(XmlReader::new(bytes))
    }
    .context("Invalid iTerm2 preset. Export the colors again as an .itermcolors file")?;
    let entries = value
        .as_dictionary()
        .context("Choose an iTerm2 color preset with a top-level dictionary.")?;
    let mut base = Palette::new();
    let mut light = Palette::new();
    let mut dark = Palette::new();
    for (key, value) in entries {
        let (name, colors) = match (key.strip_suffix(" (Light)"), key.strip_suffix(" (Dark)")) {
            (Some(name), _) => (name, &mut light),
            (_, Some(name)) => (name, &mut dark),
            (None, None) => (key.as_str(), &mut base),
        };

        if let Some(slot) = slot(name) {
            let rgb = color(value).with_context(|| format!("Invalid iTerm2 color {key:?}"))?;
            colors.insert(slot, rgb);
        }
    }
    let has_variants = !light.is_empty() || !dark.is_empty();
    base.extend(match appearance {
        Appearance::Light => light,
        Appearance::Dark => dark,
    });
    Ok(Preset {
        colors: base,
        has_variants,
    })
}

fn read(events: impl Iterator<Item = Result<OwnedEvent, plist::Error>>) -> Result<Value> {
    const MAX_EVENTS: usize = 4096;
    const MAX_DEPTH: usize = 8;
    const MAX_PAYLOAD: usize = 128 * 1024;
    let mut bounded = Vec::new();
    let mut depth = 0_usize;
    let mut payload = 0;
    for event in events {
        let event = event?;
        match &event {
            Event::StartArray(_) | Event::StartDictionary(_) => depth += 1,
            Event::EndCollection => {
                depth = depth
                    .checked_sub(1)
                    .context("Unexpected end of collection.")?;
            }
            Event::String(text) => payload += text.len(),
            Event::Data(bytes) => payload += bytes.len(),
            _ => {}
        }
        ensure!(
            bounded.len() < MAX_EVENTS && depth <= MAX_DEPTH && payload <= MAX_PAYLOAD,
            "The iTerm2 preset is too complex."
        );
        bounded.push(event);
    }

    let mut bounded = bounded.into_iter().map(Ok);
    let value = Value::from_events(&mut bounded)?;
    ensure!(bounded.next().is_none(), "Expected one color preset.");
    Ok(value)
}

fn slot(name: &str) -> Option<ColorSlot> {
    Some(match name {
        "Background Color" => ColorSlot::Background,
        "Foreground Color" => ColorSlot::Foreground,
        "Cursor Color" => ColorSlot::Cursor,
        "Selection Color" => ColorSlot::SelectionBackground,
        "Selected Text Color" => ColorSlot::SelectionForeground,
        name => {
            let index = name
                .strip_prefix("Ansi ")?
                .strip_suffix(" Color")?
                .parse::<u8>()
                .ok()?;
            if index > 15 {
                return None;
            }
            ColorSlot::Ansi(index)
        }
    })
}

fn color(value: &Value) -> Result<Rgb> {
    let dict = value
        .as_dictionary()
        .context("Expected a color dictionary.")?;
    let rgb = [
        component(dict, "Red Component")?,
        component(dict, "Green Component")?,
        component(dict, "Blue Component")?,
    ];
    if dict.contains_key("Alpha Component") {
        component(dict, "Alpha Component")?;
    }
    let rgb = match dict.get("Color Space") {
        None => rgb,
        Some(space) => match space.as_string() {
            Some("sRGB" | "Calibrated") => rgb,
            Some("P3" | "Display P3") => p3_to_srgb(rgb),
            _ => bail!("Use an sRGB or Display P3 preset."),
        },
    };
    Ok(Rgb::from_bytes(rgb.map(byte)))
}

fn component(dict: &Dictionary, name: &str) -> Result<f64> {
    let value = dict.get(name).with_context(|| format!("Missing {name}."))?;
    let number = value
        .as_real()
        .or_else(|| (value.as_unsigned_integer() == Some(0)).then_some(0.))
        .or_else(|| (value.as_unsigned_integer() == Some(1)).then_some(1.))
        .with_context(|| format!("{name} must be a number from 0 to 1."))?;
    ensure!((0.0..=1.0).contains(&number), "{name} must be from 0 to 1.");
    Ok(number)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "normalized RGB component rounds into 0 through 255"
)]
fn byte(value: f64) -> u8 {
    (value * 255.).round() as u8
}

fn p3_to_srgb(rgb: [f64; 3]) -> [f64; 3] {
    // CSS Color 4 defines the shared transfer curve and the D65 conversion matrices.
    let linear = rgb.map(|x| {
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    });
    let matrix = [
        [1.224_940_18, -0.224_940_18, 0.],
        [-0.042_056_95, 1.042_056_95, 0.],
        [-0.019_637_55, -0.078_636_05, 1.098_273_60],
    ];
    matrix.map(|row| {
        let x = row.iter().zip(linear).map(|(&a, b)| a * b).sum::<f64>();
        let x = x.clamp(0., 1.);
        if x <= 0.003_130_8 {
            12.92 * x
        } else {
            1.055_f64.mul_add(x.powf(1. / 2.4), -0.055)
        }
    })
}
