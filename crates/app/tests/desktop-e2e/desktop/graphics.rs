use super::Rig;
use crate::fixture;
use anyhow::{Context as _, Result, ensure};
use image::{Rgb, RgbImage};
use std::{env, fs};

#[derive(Debug, Default)]
struct Strokes {
    bands: usize,
    segments: usize,
    height: usize,
    longest: usize,
    right: usize,
}

fn strokes(frame: &RgbImage, ink: [u8; 3]) -> Strokes {
    let mut result = Strokes::default();
    let mut previous = false;

    for row in frame.rows() {
        let mut painted = false;
        let mut runs = 0;
        let mut run = 0;

        for (x, pixel) in row.enumerate() {
            let inside = pixel.0 == ink;
            if inside {
                run += 1;
                result.longest = result.longest.max(run);
                result.right = result.right.max(x);
            } else {
                run = 0;
            }

            runs += usize::from(inside && !painted);
            painted = inside;
        }

        result.bands += usize::from(runs != 0 && !previous);
        previous = runs != 0;
        result.height += usize::from(previous);
        result.segments = result.segments.max(runs);
    }

    result
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_text_decorations() -> Result<()> {
    use std::fmt::Write as _;

    let rig = Rig::try_new()?;
    rig.write_config(
        r#"return { terminal = {font_size = 28, ligatures = true, font_family = "FiraCode Nerd Font Mono"} }"#,
    )?;

    let (_app, window) = rig.open(&["--local"])?;
    rig.shell_pid("the shell can show styled text")?;

    let mut sample = String::from("\x1b[2J\x1b[H");
    for style in 1..=5 {
        let blue = 36 * style;
        write!(
            sample,
            "\x1b[4:{style};58:2::235:45:{blue}m                \x1b[0m\r\n"
        )?;
    }
    sample.push_str("\x1b[38;2;48;219;132;53;9m                \x1b[0m\r\n");

    sample.push_str("\x1b[38;2;233;185;75mé===  |\x1b[0m\r\n");
    sample.push_str("\x1b[38;2;115;199;96mé=\x1b[48;2;6;7;8m=\x1b[49m=  |\x1b[0m\r\n");
    sample.push_str("\x1b[1;3m=> != ===\x1b[0m\x1b[48;2;34;73;135m        \x1b[0m\r\n");

    let path = rig.path("decorations");
    fs::write(&path, sample)?;
    rig.cmd(&format!("cat {}", fixture::shell_path(&path)))?;
    fixture::until("the final row of styled text", || {
        rig.has_color(window, [34, 73, 135], 100)
    })?;

    let frame = rig.pixels(window)?;
    let single = strokes(&frame, [235, 45, 36]);
    let double = strokes(&frame, [235, 45, 72]);
    let curly = strokes(&frame, [235, 45, 108]);
    let dotted = strokes(&frame, [235, 45, 144]);
    let dashed = strokes(&frame, [235, 45, 180]);

    assert_eq!((single.bands, single.segments), (1, 1), "single underline");
    assert_eq!(double.bands, 2, "double underline");
    assert!(
        curly.height > single.height,
        "curly {curly:?}, single {single:?}"
    );
    assert!(
        dashed.segments > 1 && dotted.segments > dashed.segments,
        "dotted {dotted:?}, dashed {dashed:?}"
    );

    assert_eq!(
        strokes(&frame, [48, 219, 132]).bands,
        2,
        "overline and strikethrough"
    );

    let joined = strokes(&frame, [233, 185, 75]);
    let separate = strokes(&frame, [115, 199, 96]);
    assert!(
        separate.longest > 0 && joined.longest > separate.longest * 2,
        "joined {joined:?}, separate {separate:?}"
    );
    assert_eq!(joined.right, separate.right, "bar after the ligature");

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_custom_cell_width_keeps_text_on_the_grid() -> Result<()> {
    let rig = Rig::try_new()?;
    rig.write_config(
        r#"return { terminal = {font_size = 28, cell_width = 40, ligatures = false, font_family = "FiraCode Nerd Font Mono"} }"#,
    )?;

    let (_app, window) = rig.open(&["--local"])?;
    rig.shell_pid("the shell accepts the grid sample")?;

    let path = rig.path("grid");
    fs::write(
        &path,
        concat!(
            "\x1b[2J\x1b[H\x1b[38;2;233;185;75mé12345|\x1b[0m",
            "\x1b[2;7H\x1b[38;2;115;199;96m|\x1b[0m",
            "\x1b[3;1H\x1b[38;2;179;95;225m      |     \x1b[0m",
            "\x1b[4;1H\x1b[48;2;34;73;135m    \x1b[0m\r\n",
        ),
    )?;

    rig.cmd(&format!("cat {}", fixture::shell_path(&path)))?;
    fixture::until("the grid sample", || {
        rig.has_color(window, [34, 73, 135], 100)
    })?;

    let frame = rig.pixels(window)?;
    let reference = strokes(&frame, [115, 199, 96]);
    let run = strokes(&frame, [233, 185, 75]);
    let padded = strokes(&frame, [179, 95, 225]);

    assert_eq!(
        padded.right, reference.right,
        "column seven after leading spaces"
    );
    assert!(reference.right > 0, "the bar at column seven is visible");
    assert_eq!(
        run.right, reference.right,
        "the last bar must be in column seven"
    );

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_synchronized_output_recovers_without_input() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    rig.shell_pid("the shell is ready for a synchronized redraw")?;

    let path = rig.path("redraw");
    fs::write(
        &path,
        "\x1b[2J\x1b[H\x1b[48;2;34;73;135m        \x1b[0m\r\n",
    )?;
    let show = format!("cat {}", fixture::shell_path(&path));
    rig.cmd(&show)?;
    fixture::until("the complete frame", || {
        rig.has_color(window, [34, 73, 135], 100)
    })?;

    fs::write(
        &path,
        "\x1b[?2026h\x1b[2J\x1b[H\x1b[48;2;115;199;96m        \x1b[0m\r\n",
    )?;
    rig.cmd(&show)?;
    fixture::until(
        "the timeout paints the new frame without more input",
        || rig.has_color(window, [115, 199, 96], 100),
    )?;
    ensure!(!rig.has_color(window, [34, 73, 135], 100)?);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_overview_advances_idle_kitty_images() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    rig.shell_pid("the first shell accepts graphics commands")?;

    let path = rig.path("animation");
    fs::write(
        &path,
        concat!(
            "\x1b[2J\x1b[H",
            "\x1b_Ga=T,q=2,f=32,i=1,s=1,v=1,c=24,r=9;/wAA/w==\x1b\\",
            "\x1b_Ga=f,q=2,f=32,i=1,s=1,v=1,z=180;AAD//w==\x1b\\",
            "\x1b_Ga=a,q=2,i=1,r=1,z=180\x1b\\",
            "\x1b_Ga=a,q=2,i=1,s=3\x1b\\",
        ),
    )?;

    rig.cmd(&format!("cat {}", fixture::shell_path(&path)))?;
    let red = || rig.has_color(window, [255, 0, 0], 200);
    let blue = || rig.has_color(window, [0, 0, 255], 200);
    fixture::until("the first tab displays the image", red)?;

    rig.display.keys(&["alt+t"])?;
    let second = rig.shell_pid("the active tab has no image")?;
    fixture::until("the image is hidden", || Ok(!red()? && !blue()?))?;

    rig.display.keys(&["alt+g"])?;

    fixture::until("the red frame in the overview", red)?;
    fixture::until("the blue frame in the overview", blue)?;
    fixture::until("the preview loops back to red", red)?;
    rig.screenshot(Some(window), "tab-animation.png")?;

    rig.display.keys(&["Escape"])?;
    rig.expect_shell(second, "Escape keeps the original active tab")
}

#[test]
#[ignore = "requires a private Wayland display and kitten"]
fn desktop_inline_graphics() -> Result<()> {
    for hosted in [false, true] {
        inline_graphics(hosted).with_context(|| format!("inline graphics with hosted={hosted}"))?;
    }

    Ok(())
}

fn inline_graphics(hosted: bool) -> Result<()> {
    let mut rig = Rig::try_new()?;
    let publisher = if hosted {
        rig.start_host(None)?;
        Some(rig.publish(&[])?)
    } else {
        None
    };

    let remote = publisher
        .as_ref()
        .map(|(_, ticket)| ["--iroh", ticket.trim()]);
    let args = remote.as_ref().map_or(&[][..], |args| args.as_slice());
    let (mut app, mut window) = rig.open(args)?;
    rig.wait_for_host(
        window,
        if hosted {
            "Build machine"
        } else {
            "This computer"
        },
    )?;
    let pid = rig.shell_pid("the shell accepts graphics commands")?;

    // A login shell may replace PATH. Use kitten from the pinned test shell.
    let kitten = env::split_paths(&env::var_os("PATH").context("Missing test PATH")?)
        .map(|directory| directory.join("kitten"))
        .find(|path| path.is_file())
        .context("kitten is missing from the desktop test shell")?;
    let kitten = fixture::shell_path(&kitten);

    let support = rig.path("support");
    rig.cmd(&format!(
        "{kitten} icat --detect-support --detection-timeout=3 2>{}",
        fixture::shell_path(&support)
    ))?;
    let result = fixture::nonempty(&support, "kitten reads the terminal replies")?;
    ensure!(result.trim() == "memory", "kitten detected {result:?}");

    let file = rig.path("image with spaces.png");
    let draw = rig.path("draw");
    let command = format!("sh {}", fixture::shell_path(&draw));

    for (mode, stdin, color) in [
        ("stream", false, [255, 140, 0]),
        ("file", false, [95, 160, 210]),
        ("file", true, [36, 184, 93]),
        ("memory", false, [193, 35, 151]),
    ] {
        RgbImage::from_pixel(180, 152, Rgb(color)).save(&file)?;
        let input = if stdin { "--stdin=yes <" } else { "--stdin=no" };
        fs::write(
            &draw,
            format!(
                r"printf '\033[2J\033[H'
{kitten} icat --engine=builtin --transfer-mode={mode} --place=10x4@0x0 --image-id=42 {input} {}",
                fixture::shell_path(&file)
            ),
        )?;

        rig.cmd(&command)?;
        let visible = |window| rig.has_color(window, color, 3000);
        if let Err(error) = fixture::until("inline image appears in the pane", || visible(window)) {
            rig.screenshot(Some(window), "missing-graphics.png")?;
            return Err(error.context(format!("mode={mode}, stdin={stdin}")));
        }

        fs::remove_file(&file)?;
        drop(app);
        (app, window) = rig.open(args)?;
        fixture::until("image returns on reattachment", || visible(window))?;

        rig.cmd(r"printf '\033_Ga=d,d=A\033\\'")?;
        fixture::until("Kitty delete removes the image", || Ok(!visible(window)?))?;
    }

    rig.expect_shell(pid, "shell after image deletion")?;

    Ok(())
}
