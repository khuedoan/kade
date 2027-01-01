mod animation;

use super::{Rig, rgb};
use crate::fixture::{self, WAIT};
use anyhow::{Context as _, Result, ensure};
use kade_config::theme::DARK;
use std::ffi::OsStr;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_rich_file_previews() -> Result<()> {
    for transport in ["local", "socket", "iroh"] {
        let mut rig = Rig::try_new()?;
        if transport != "local" {
            rig.start_host(None)?;
        }

        let publisher = (transport == "iroh")
            .then(|| rig.publish(&[]))
            .transpose()?;
        let directory = rig.session_dir();
        let args = match &publisher {
            Some((_, ticket)) => vec!["--iroh", ticket.trim()],
            None if transport == "socket" => vec![
                "--host-dir",
                directory.to_str().context("Invalid host path")?,
            ],
            None => vec!["--local"],
        };

        let (_app, window) = rig.open(&args)?;
        let result = preview_from_shell(&rig, window);

        if result.is_err() {
            rig.screenshot(Some(window), &format!("preview-{transport}.png"))?;
        }
        result.with_context(|| format!("preview via {transport}"))?;
    }

    Ok(())
}

fn preview_samples(rig: &Rig) -> Result<PathBuf> {
    use std::fmt::Write as _;

    let project = rig.path("project");
    fs::create_dir(&project)?;
    fs::write(
        project.join("notes.md"),
        "# Release checklist

Run `cargo test --locked --workspace` before you tag a build.

## Check the archive

- Extract the binary into a clean directory.
- Run `kade --version` and check the build number.
- Start a local shell and split the pane.

> Keep the previous release until both checks pass.

| Target | Environment | Command |
| --- | --- | --- |
| Workspace | Rust | `just test` |
| Desktop | Wayland | `just test-desktop` |

## Install

```sh
cargo install --locked --path crates/desktop
```
",
    )?;

    fs::write(
        project.join("logo.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="120"><rect width="160" height="120" fill="#16cf91"/></svg>"##,
    )?;

    fs::write(
        project.join("main.rs"),
        r#"use std::env;

fn main() {
    let name = env::args().nth(1).unwrap_or_else(|| "world".into());
    println!("Hello, {name}! Welcome to the workspace.");
}
"#,
    )?;

    fs::write(rig.path("logo.svg"), "stale directory")?;
    image::RgbImage::from_pixel(160, 120, image::Rgb([144, 69, 214]))
        .save(project.join("changelog.png"))?;
    fs::rename(project.join("changelog.png"), project.join("CHANGELOG"))?;

    let mut missing = String::new();
    for i in 0..130 {
        write!(missing, "{i}.x ")?;
    }
    fs::write(
        project.join("listing"),
        format!(
            "\x1b[2J\x1b[H{missing}notes.md missing.txt \x1b[48;2;46;95;180mlogo.svg\x1b[0m ./main.rs:1:1 CHANGELOG\r\n"
        ),
    )?;

    Ok(project)
}

fn highlighted_name(rig: &Rig, window: u64) -> Result<Option<(u32, u32)>> {
    let frame = rig.pixels(window)?;
    Ok(frame
        .enumerate_pixels()
        .find(|(_, _, p)| p.0 == [46, 95, 180])
        .map(|(x, y, _)| (x + 10, y + 6)))
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_preview_on_a_partly_visible_row() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;
    let pid = rig.shell_pid("the shell accepts input")?;

    let project = preview_samples(&rig)?;
    rig.cmd(&format!(
        r"cd {} && yes history | head -n 160; printf '\033[2J\033[HCHANGELOG\033[999;1H\033[48;2;46;95;180mlogo.svg\033[0m'; IFS= read -r value",
        fixture::shell_path(&project)
    ))?;
    let (x, y) = fixture::wait("the SVG on the last row", WAIT, || {
        highlighted_name(&rig, window)
    })?;

    let d = &rig.display;
    d.move_pointer(window, x, y)?;
    d.scroll_vertical(-2.)?;
    let shifted = || Ok(highlighted_name(&rig, window)? == Some((x, y + 6)));
    fixture::until("six pixels of the last row scroll offscreen", shifted)?;

    d.move_pointer(window, x, y + 6)?;
    d.keys(&["alt+shift+q"])?;
    fixture::until("the pointer selects the SVG below the first file", || {
        let frame = rig.pixels(window)?;
        Ok(frame.pixels().filter(|p| p.0 == [22, 207, 145]).count() > 4000)
    })?;

    d.keys(&["Escape"])?;
    fixture::until("Escape restores the partial row", shifted)?;
    d.keys(&["Return"])?;
    rig.expect_shell(pid, "the same shell resumes")?;

    Ok(())
}

fn watch_preview_size(rig: &Rig, project: &Path) -> Result<PathBuf> {
    let resized = rig.path("preview-resized");

    // Some interactive shells defer WINCH traps until the next keystroke.
    // Arm a foreground reader before the highlighted name becomes visible.
    let probe = rig.path("preview.py");
    fs::write(
        &probe,
        r"import signal, sys
from pathlib import Path
signal.signal(signal.SIGWINCH, lambda *_: Path(sys.argv[1]).touch())
sys.stdout.buffer.write(Path('listing').read_bytes())
sys.stdout.flush()
input()
",
    )?;

    rig.cmd(&format!(
        "printf '\\033]7;file://%s\\007' \"$HOME\" && cd {} && python3 {} {}",
        fixture::shell_path(project),
        fixture::shell_path(&probe),
        fixture::shell_path(&resized),
    ))?;

    Ok(resized)
}

fn shows(frame: &image::RgbImage, color: [u8; 3], count: usize) -> bool {
    frame
        .pixels()
        .filter(|pixel| {
            pixel
                .0
                .into_iter()
                .zip(color)
                .all(|(actual, expected)| actual.abs_diff(expected) < 8)
        })
        .take(count)
        .count()
        == count
}

fn preview_from_shell(rig: &Rig, window: u64) -> Result<()> {
    let pid = rig.shell_pid("the shell accepts input")?;
    let project = preview_samples(rig)?;
    let resized = watch_preview_size(rig, &project)?;
    let (x, y) = fixture::wait("the highlighted filename", WAIT, || {
        highlighted_name(rig, window)
    })?;
    let visible = |color, count| -> Result<bool> { Ok(shows(&rig.pixels(window)?, color, count)) };

    rig.display.move_pointer(window, x, y)?;
    rig.display.keys(&["alt+shift+q"])?;
    fixture::until("Quick preview starts on the SVG under the pointer", || {
        visible([22, 207, 145], 4000)
    })?;

    rig.display.keys(&["Left"])?;
    fixture::until("Markdown inline code uses the theme color", || {
        visible(rgb(DARK.warning), 45)
    })?;

    let frame = rig.pixels(window)?;
    let commands = frame
        .enumerate_pixels()
        .filter(|(x, _, pixel)| *x > frame.width() / 2 && pixel.0 == rgb(DARK.warning))
        .count();
    ensure!(commands > 10, "The command column must be on the right");
    rig.screenshot(Some(window), "markdown-preview.png")?;

    rig.display.keys(&["Right", "Right"])?;
    fixture::until("source string uses the theme color", || {
        visible(rgb(DARK.success), 45)
    })?;
    rig.screenshot(Some(window), "source-preview.png")?;
    ensure!(
        !resized.exists(),
        "Opening or stepping a preview resized the shell"
    );

    rig.display.resize(window, 360, 640)?;
    fixture::until(
        "a real window resize reaches the foreground program",
        || Ok(resized.exists()),
    )?;
    fixture::until("the source preview fits a narrow window", || {
        let frame = rig.pixels(window)?;
        Ok(frame.dimensions() == (360, 640) && shows(&frame, rgb(DARK.success), 45))
    })?;
    rig.screenshot(Some(window), "source-preview-narrow.png")?;

    rig.display.keys(&["shift+Right"])?;
    fixture::until(
        "horizontal scrolling reveals the end of the source line",
        || {
            let frame = rig.pixels(window)?;
            Ok(!shows(&frame, rgb(DARK.error), 12) && shows(&frame, rgb(DARK.success), 45))
        },
    )?;
    rig.screenshot(Some(window), "source-preview-scrolled.png")?;

    rig.display.keys(&["shift+Left"])?;
    fixture::until(
        "horizontal scrolling returns to the source keywords",
        || visible(rgb(DARK.error), 12),
    )?;

    rig.display.move_pointer(window, 65, 77)?;
    rig.display.click()?;
    fixture::until("an extensionless file is detected by content", || {
        visible([144, 69, 214], 4000)
    })?;

    rig.display.keys(&["Left", "Left", "Left"])?;
    fixture::until("the narrow window returns to Markdown", || {
        visible(rgb(DARK.warning), 45)
    })?;
    rig.screenshot(Some(window), "markdown-narrow.png")?;

    rig.display.keys(&["shift+Right"])?;
    fixture::until("the command column scrolls into view", || {
        let frame = rig.pixels(window)?;
        Ok(frame
            .enumerate_pixels()
            .filter(|(x, y, pixel)| *x > 180 && *y > 340 && pixel.0 == rgb(DARK.warning))
            .count()
            > 10)
    })?;
    rig.screenshot(Some(window), "markdown-narrow-scrolled.png")?;

    fs::remove_file(&resized)?;
    rig.display.keys(&["Escape", "Return"])?;
    let after = rig.shell_pid("Escape returns keyboard input to the same shell")?;
    ensure!(after == pid, "Preview changed shells");
    ensure!(!resized.exists(), "Closing the preview resized the shell");
    ensure!(!visible([22, 207, 145], 4000)?);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_file_previews() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let opened = rig.record_opens()?;
    fixture::set(&mut rig.display.env, "TMPDIR", rig.root.path());
    let (_publisher, ticket) = rig.publish(&[])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;
    rig.shell_pid("file preview shell accepts input")?;

    let first = rig.path("first-preview.txt");
    let second = rig.path("second-preview.txt");
    let image = rig.path("image-preview.png");
    let pdf = rig.path("untrusted-name.desktop");
    fs::write(&pdf, PDF)?;
    let image_color = image::Rgb([20, 207, 123]);
    image::RgbImage::from_pixel(160, 120, image_color).save(&image)?;

    let older = UNIX_EPOCH + Duration::from_secs(3600);
    let set_old_access_time = |path: &Path| -> Result<()> {
        File::open(path)?.set_times(fs::FileTimes::new().set_accessed(older))?;
        Ok(())
    };

    for path in [&first, &second] {
        fs::write(path, "Preview")?;
        set_old_access_time(path)?;
    }

    rig.cmd(&format!(
        "printf '\\033]8;;file://%s\\007first\\033]8;;\\007\\r\\n\\033]8;;file://%s\\007second\\033]8;;\\007\\r\\n\\033]8;;file://%s\\007image\\033]8;;\\007\\r\\n\\033]8;;file://%s\\007pdf\\033]8;;\\007\\r\\n\\033[48;2;46;95;180m        \\033[0m\\r\\n' {} {} {} {}",
        fixture::shell_path(&first),
        fixture::shell_path(&second),
        fixture::shell_path(&image),
        fixture::shell_path(&pdf)
    ))?;
    fixture::until("the desktop renders the links", || {
        rig.has_color(window, [46, 95, 180], 100)
    })?;

    rig.palette("Preview visible file")?;
    fixture::until("the file link picker shows a selection", || {
        rig.picker_has_selection(window, 70)
    })?;
    rig.screenshot(Some(window), "file-preview-picker.png")?;

    rig.cli(&[
        "send",
        "--submit",
        "main",
        "printf '\\033[2J\\033[12;1H\\033[48;2;211;75;31m        \\033[0m\\r\\n'",
    ])?;
    fixture::until("the desktop renders the replacement viewport", || {
        Ok(rig
            .pixels(window)?
            .pixels()
            .filter(|pixel| {
                let [red, green, blue] = pixel.0;
                red.saturating_sub(green) > 45 && green < 85 && blue < 68
            })
            .take(100)
            .count()
            == 100)
    })?;

    rig.display.type_text("first-preview.txt", 4)?;
    rig.display.keys(&["space"])?;
    fixture::until("initial preview reads the first file", || {
        Ok(fs::metadata(&first)?.accessed()? > older)
    })?;

    rig.display.keys(&["Right"])?;
    fixture::until("next preview reads the second file", || {
        Ok(fs::metadata(&second)?.accessed()? > older)
    })?;

    set_old_access_time(&first)?;
    rig.display.keys(&["Left"])?;
    fixture::until("previous preview returns to the first file", || {
        Ok(fs::metadata(&first)?.accessed()? > older)
    })?;

    rig.display.keys(&["Right", "Right"])?;
    fixture::until("preview displays the host image", || {
        rig.has_color(window, image_color.0, 100)
    })?;

    pdf_pages(&rig, window, &pdf, &opened)?;
    named_images(&rig, window, &image, image_color)?;
    empty_session(&rig, window)
}

const PDF: &[u8] = include_bytes!("../two-pages.pdf");

fn pdf_pages(rig: &Rig, window: u64, pdf: &Path, opened: &Path) -> Result<()> {
    rig.display.keys(&["Right"])?;
    let first_page = || rig.has_color(window, [255, 0, 0], 100);
    fixture::until("preview displays the first PDF page", first_page)?;

    let frame = rig.pixels(window)?;
    let red = |x, y| frame.get_pixel(x, y).0 == [255, 0, 0];
    let width = (0..frame.width())
        .filter(|&x| red(x, frame.height() / 2))
        .count();
    let height = (0..frame.height())
        .filter(|&y| red(frame.width() / 2, y))
        .count();

    ensure!(
        width > 100 && width.abs_diff(height) <= 2,
        "The square PDF was clipped to {width} × {height}"
    );
    ensure!(
        !red(frame.width() / 2, frame.height() - 80),
        "PDF overlaps its page controls"
    );
    rig.screenshot(Some(window), "pdf-preview.png")?;

    rig.display.keys(&["PageDown"])?;
    fixture::until("preview renders page two", || {
        rig.has_color(window, [0, 0, 255], 100)
    })?;

    rig.display.keys(&["Home", "End", "Home"])?;
    fixture::until("the last PDF page request wins", first_page)?;
    ensure!(!opened.exists());

    rig.display.keys(&["ctrl+o"])?;
    let copy = PathBuf::from(fixture::nonempty(opened, "system viewer path")?);
    ensure!(copy.extension() == Some(OsStr::new("pdf")));
    ensure!(fs::read(&copy)? == PDF);

    fs::remove_file(opened)?;
    rig.display.keys(&["ctrl+o"])?;
    let next = fixture::nonempty(opened, "reopened viewer path")?;
    ensure!(Path::new(&next) == copy);
    fs::write(pdf, b"Replaced document")?;
    fixture::until("the preview drops the replaced PDF", || Ok(!first_page()?))?;
    fs::write(pdf, PDF)?;
    fixture::until("the preview reloads the restored PDF", first_page)?;
    rig.display.keys(&["End", "Escape"])?;

    Ok(())
}

fn named_images(rig: &Rig, window: u64, image: &Path, image_color: image::Rgb<u8>) -> Result<()> {
    rig.palette("quick look")?;
    rig.cmd(image.to_str().context("Invalid image path")?)?;
    fixture::until("preview opens from an absolute path", || {
        rig.has_color(window, image_color.0, 100)
    })?;
    rig.palette("Close pane")?;

    let quoted = rig.path("release #1.png");
    let quoted_color = image::Rgb([239, 87, 43]);
    image::RgbImage::from_pixel(160, 120, quoted_color).save(&quoted)?;
    let fixture = rig.path("preview-names");
    fs::write(
        &fixture,
        format!(
            "\x1b[2J\x1b[H\x1b]8;;file://{}\x07first\x1b]8;;\x07\r\n\"{}\"\r\n\x1b[48;2;37;81;117m        \x1b[0m\r\n",
            image.display(),
            quoted.display()
        ),
    )?;

    rig.cmd(&format!("cat {}", fixture::shell_path(&fixture)))?;
    fixture::until("the remote terminal shows the new file paths", || {
        rig.has_color(window, [37, 81, 117], 100)
    })?;

    for direct in [false, true] {
        if direct {
            rig.palette("Preview file")?;
            rig.cmd(image.to_str().context("Image path")?)?;
        } else {
            rig.display.keys(&["alt+shift+q"])?;
        }

        fixture::until(
            if direct {
                "Preview file opens the image"
            } else {
                "Quick Preview opens the image"
            },
            || rig.has_color(window, image_color.0, 100),
        )?;

        rig.display.keys(&["Right"])?;
        fixture::until("the next quoted path opens", || {
            rig.has_color(window, quoted_color.0, 100)
        })?;
        if direct {
            rig.palette("Close pane")?;
        } else {
            rig.display.keys(&["Escape"])?;
        }
    }

    Ok(())
}

fn empty_session(rig: &Rig, window: u64) -> Result<()> {
    rig.create_empty_session("Empty")?;

    for command in ["Quick preview", "Preview visible file", "Insert file"] {
        rig.display.keys(&["alt+p"])?;
        fixture::until("the command palette shows a selection", || {
            rig.picker_has_selection(window, 70)
        })?;

        rig.display.type_text(command, 8)?;
        fixture::until("the empty session hides pane file commands", || {
            Ok(!rig.picker_has_selection(window, 70)?)
        })?;
        rig.display.keys(&["Escape"])?;
    }

    Ok(())
}
