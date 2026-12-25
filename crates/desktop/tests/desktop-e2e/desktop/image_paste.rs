use super::Rig;
use crate::fixture;
use anyhow::{Result, ensure};
use image::codecs::png::PngEncoder;
use std::fs;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_image_paste_local() -> Result<()> {
    paste_image(&mut Rig::try_new()?, &["--local"])
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_image_paste_hosted() -> Result<()> {
    use anyhow::Context as _;

    let mut rig = Rig::with_host()?;
    let directory = rig.session_dir();
    let directory = directory.to_str().context("Invalid host path")?;
    paste_image(&mut rig, &["--host-dir", directory])
}

pub(super) fn image_bytes() -> Result<Vec<u8>> {
    use image::ImageEncoder as _;

    let mut png = Vec::new();
    PngEncoder::new(&mut png).write_image(&[12, 34, 56], 1, 1, image::ExtendedColorType::Rgb8)?;
    Ok(png)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_image_paste_over_iroh() -> Result<()> {
    let rig = Rig::with_host()?;
    let (publisher, ticket) = rig.publish(&[])?;
    let (_app, _) = rig.open(&["--iroh", ticket.trim()])?;
    rig.attached_shell()?;

    let png = image_bytes()?;
    let input = rig.record_input()?;
    let output = rig.path("output");
    let command = format!("cat > {} ", fixture::shell_path(&output));
    rig.display.type_text(&command, 4)?;
    fixture::until("the terminal receives the command", || {
        Ok(fs::read_to_string(&input)? == command)
    })?;

    rig.display.write_clipboard_bytes("image/png", &png)?;
    super::while_paused(&publisher, || {
        rig.display.keys_with_delay(&["ctrl+shift+v", "Return"], 0)
    })?;

    fixture::until("the terminal receives the submitted path", || {
        let received = fs::read_to_string(&input)?;
        let Some((line, _)) = received.split_once('\n') else {
            return Ok(false);
        };

        ensure!(
            line.ends_with(".png'"),
            "Enter arrived before the path. Got {received:?}"
        );
        Ok(output.exists() && fs::read(&output)? == png)
    })
}

fn paste_image(rig: &mut Rig, args: &[&str]) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;

    let png = image_bytes()?;
    let directory = rig.path("user's images");
    fs::create_dir(&directory)?;
    fixture::set(&mut rig.display.env, "TMPDIR", &directory);

    let (mut app, _) = rig.open(args)?;
    rig.attached_shell()?;
    let input = rig.record_input()?;
    let output = rig.path("output");
    rig.display
        .type_text(&format!("cat > {} ", fixture::shell_path(&output)), 4)?;

    rig.display.write_clipboard_bytes("image/png", &png)?;
    rig.display.keys(&["ctrl+shift+v"])?;
    fixture::until("a quoted PNG path reaches the shell", || {
        Ok(fs::read_to_string(&input)?.ends_with(".png'"))
    })?;
    ensure!(!output.exists(), "Paste submitted the command");

    rig.display.keys(&["Return"])?;
    fixture::until("the shell reads the original image bytes", || {
        Ok(output.exists() && fs::read(&output)? == png)
    })?;

    let paths = super::collect_files(&directory, "png")?;
    let [path] = paths.as_slice() else {
        anyhow::bail!("Expected one temporary image, found {paths:?}");
    };
    ensure!(path.metadata()?.permissions().mode() & 0o777 == 0o600);

    let second = rig.path("second");
    rig.display
        .type_text(&format!("cat > {} ", fixture::shell_path(&second)), 4)?;
    rig.display
        .keys_with_delay(&["ctrl+shift+v", "Return"], 0)?;
    fixture::until("Enter follows the pasted image path", || {
        Ok(second.exists() && fs::read(&second)? == png)
    })?;

    rig.display.keys(&["alt+F4"])?;
    app.exited_cleanly()?;
    ensure!(
        super::collect_files(&directory, "png")?.is_empty(),
        "Kade left a clipboard image on disk"
    );

    Ok(())
}
