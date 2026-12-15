use super::Ui;
use std::array;

/// Blend two parts foreground with one part background for faint text.
#[must_use]
pub fn faint(fg: u32, bg: u32) -> u32 {
    let channel = |shift: u32| {
        let front = (fg >> shift) & 255;
        let back = (bg >> shift) & 255;
        (2 * front + back + 1) / 3
    };
    (channel(16) << 16) | (channel(8) << 8) | channel(0)
}

fn luminance(color: u32) -> f32 {
    use std::sync::LazyLock;

    static LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
        array::from_fn(|i| {
            let value =
                f32::from(u8::try_from(i).expect("index in a 256-entry channel table")) / 255.;
            if value <= 0.04045 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        })
    });

    let channel = |shift: u32| LINEAR[((color >> shift) & 255) as usize];
    let red_green = channel(8).mul_add(0.7152, 0.2126 * channel(16));
    channel(0).mul_add(0.0722, red_green)
}

/// Improve text contrast without revealing intentionally hidden text.
#[must_use]
pub fn readable(fg: u32, bg: u32) -> u32 {
    if fg == bg {
        return fg;
    }

    let back = luminance(bg) + 0.05;
    let sufficient = |color| {
        let front = luminance(color) + 0.05;
        front.max(back) >= 4.5 * front.min(back)
    };
    if sufficient(fg) {
        return fg;
    }

    let target = if sufficient(0) { 0 } else { 255 };
    let blend = |step: u32| {
        let channel =
            |shift: u32| (((fg >> shift) & 255) * (255 - step) + target * step + 127) / 255;
        (channel(16) << 16) | (channel(8) << 8) | channel(0)
    };

    let (mut low, mut high) = (0, 255);
    while low + 1 < high {
        let mid = u32::midpoint(low, high);
        if sufficient(blend(mid)) {
            high = mid;
        } else {
            low = mid;
        }
    }

    blend(high)
}

/// Keep cursor fills and status labels visible, including on a matching background.
#[must_use]
pub fn readable_accent(fill: u32, background: u32) -> u32 {
    if fill == background {
        contrasting_text(background)
    } else {
        readable(fill, background)
    }
}

fn contrasting_text(background: u32) -> u32 {
    if luminance(background) > 0.179 {
        0
    } else {
        0xff_ff_ff
    }
}

/// Keep labels, icons and hover controls legible on a program's header color.
#[must_use]
pub fn program_header(ui: Ui, background: u32) -> Ui {
    let text = contrasting_text(background);
    Ui {
        title: text,
        muted: text,
        surface: faint(background, text ^ 0xff_ff_ff),
        ..ui
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::DARK;

    #[test]
    fn program_headers_contrast_with_text_and_hovered_controls() {
        for background in [
            0, 0x75_75_75, 0x76_76_76, 0x00_a0_00, 0xff_00_00, 0xff_ff_ff,
        ] {
            let ui = program_header(DARK, background);

            for (fg, bg) in [
                (ui.title, background),
                (ui.muted, background),
                (ui.muted, ui.surface),
            ] {
                let a = luminance(fg) + 0.05;
                let b = luminance(bg) + 0.05;
                assert!(a.max(b) >= 4.5 * a.min(b), "{fg:06x} on {bg:06x}");
            }
        }
    }

    #[test]
    fn color_correction_preserves_visible_and_hidden_colors() {
        assert_eq!(readable(0x16_16_17, 0xff_ff_ff), 0x16_16_17);
        assert_eq!(readable(0xff_ee_ee, 0xff_ee_ee), 0xff_ee_ee);

        for (fg, bg) in [
            (0xf2_ed_de, 0xff_ff_ff),
            (0x0b_1b_16_u32, 0x15_15_15),
            (0x88_88_88, 0x77_77_77),
        ] {
            let a = luminance(readable(fg, bg)) + 0.05;
            let b = luminance(bg) + 0.05;
            assert!(a.max(b) / a.min(b) >= 4.5);
        }
    }
}
