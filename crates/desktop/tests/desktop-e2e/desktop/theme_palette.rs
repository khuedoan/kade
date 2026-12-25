//! The same shell stays attached while the client redraws existing output.

use super::Rig;
use crate::fixture;
use anyhow::Result;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn local_text_follows_the_active_palette() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&["--local"])?;

    verify_palette(&rig, window, "local")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn remote_text_follows_the_active_palette() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_publisher, ticket) = rig.publish(&[])?;
    let (_app, window) = rig.open(&["--iroh", ticket.trim()])?;

    verify_palette(&rig, window, "remote")
}

fn verify_palette(rig: &Rig, window: u64, source: &str) -> Result<()> {
    let pid = rig.shell_pid("shell before the color change")?;

    let set_theme = |enabled: bool, red: &str| {
        rig.write_config(&format!(
            r##"return {{ theme = {{
                mode = "dark",
                dark = {{
                    force_palette_for_text = {enabled},
                    palette = {{ [180] = "{red}", [181] = "#294be5" }}
                }}
            }} }}"##
        ))
    };

    let block = r"\342\226\210";

    set_theme(false, "#e62169")?;
    rig.cmd(&format!(
        r"printf '\033[2J\033[H\n  \033[38;2;245;60;85m{block} RGB text     \033[38;5;21m{block} Indexed text     \033[48;2;32;43;56m    \033[0m\n\n'"
    ))?;

    let check = |name: &str, red, blue| -> Result<()> {
        fixture::until(name, || {
            let pixels = rig.pixels(window)?;
            Ok(pixels.rows().any(|mut row| {
                row.any(|p| p.0 == red)
                    && row.any(|p| p.0 == blue)
                    && row.any(|p| p.0 == [32, 43, 56])
            }))
        })?;

        rig.screenshot(Some(window), &format!("palette-{source}-{name}.png"))
    };

    check("original", [245, 60, 85], [0, 0, 255])?;

    set_theme(true, "#e62169")?;
    check("matched", [230, 33, 105], [41, 75, 229])?;

    set_theme(true, "#fd2660")?;
    check("changed", [253, 38, 96], [41, 75, 229])?;

    set_theme(false, "#fd2660")?;
    check("restored", [245, 60, 85], [0, 0, 255])?;

    rig.expect_shell(pid, "shell after four changes to the same output")
}
