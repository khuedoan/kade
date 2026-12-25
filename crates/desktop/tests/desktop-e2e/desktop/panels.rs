use super::Rig;
use super::catalog::HostTerminal;
use crate::fixture;
use anyhow::{Result, ensure};
use std::fs;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_lua_panels() -> Result<()> {
    use anyhow::Context as _;

    let mut rig = Rig::try_new()?;
    rig.start_named_host(None, "Server")?;
    let (_publisher, ticket) = rig.publish(&[])?;

    let example = include_str!("../../../examples/workspace.lua");
    rig.write_config(example)?;
    let (_app, window) = rig.open(&["--local", "--iroh", ticket.trim()])?;
    let d = &rig.display;
    let initial = rig.fitted_shell("panel-first")?;

    rig.palette("Rename pane")?;
    rig.cmd("Review")?;
    rig.expect_line("# Reviewed code, tests", || {
        d.keys(&["alt+e"])?;
        rig.screenshot(Some(window), "workspace-monitor.png")?;
        d.keys(&["Return", "Down", "Return"])?;
        rig.screenshot(Some(window), "review-choices.png")?;
        d.keys(&["Return", "s", "u", "Return", "ctrl+Return", "Return"])
    })?;

    let docked = rig.resized_shell("docked", Some(initial.size))?;
    ensure!(
        docked.pid == initial.pid && docked.size.columns < initial.size.columns,
        "Panel must resize the original PTY"
    );

    d.keys(&["alt+e"])?;
    assert_eq!(rig.resized_shell("closed", Some(docked.size))?, initial);

    rig.palette("Workspace monitor")?;
    d.keys(&["Down", "Down"])?;
    let terminals = rig.terminals()?;
    let terminal = terminals.first().context("Missing remote terminal")?;
    rig.cli(&[
        "send",
        "--submit",
        &terminal.name,
        "printf '\\033]7501;state=done:app=Build\\007'",
    ])?;

    let has_progress_bar = || progress_bar(&rig, window);
    fixture::until("the background job finished", has_progress_bar)?;
    assert_eq!(rig.viewers()?.get(&terminal.pid), Some(&0));
    rig.screenshot(Some(window), "workspace-live.png")?;

    d.keys(&["Return"])?;
    fixture::until(
        "selecting the remote row switches host in the same window",
        || {
            Ok(d.windows()?
                .iter()
                .any(|w| w.id == window && w.name.as_deref() == Some("Kade · Server")))
        },
    )?;

    let remote = rig.fitted_shell("panel-second")?;
    assert_eq!(remote.pid, terminal.pid);
    assert_eq!(rig.viewers()?.get(&terminal.pid), Some(&1));
    ensure!(remote.pid != initial.pid && remote.size.columns == docked.size.columns);
    rig.screenshot(Some(window), "workspace-remote.png")?;

    let width = d.geometry(window)?.width;
    d.move_pointer(window, width - 22, 22)?;
    d.click()?;
    let restored = rig.resized_shell("panel-pointer", Some(remote.size))?;
    ensure!(restored.pid == remote.pid && restored.size.columns == initial.size.columns);

    rig.write_config(&example.replace("width = 400", "open = true, width = 400"))?;
    assert_eq!(
        rig.resized_shell("panel-reload", Some(restored.size))?,
        remote
    );

    let rect = d.geometry(window)?;
    d.resize(window, 320, rect.height)?;
    fixture::until("a narrow panel does not hide a focused shell", || {
        Ok(!has_progress_bar()?)
    })?;

    d.keys(&["alt+e"])?;
    fixture::until("the shortcut opens a narrow panel", has_progress_bar)?;
    rig.screenshot(Some(window), "workspace-narrow.png")?;

    d.keys(&["Escape"])?;
    fixture::until("Esc uncovers the terminal", || Ok(!has_progress_bar()?))?;
    assert_eq!(rig.shell_geometry("after-esc")?.pid, remote.pid);

    d.keys(&["alt+e", "Down", "Return"])?;
    fixture::until("choosing a pane uncovers its terminal", || {
        Ok(!has_progress_bar()?)
    })?;
    assert_eq!(rig.shell_geometry("after-switch")?.pid, initial.pid);

    d.resize(window, rect.width, rect.height)?;
    d.keys(&["alt+e", "Escape"])?;
    fixture::until("Esc keeps the panel docked in wide windows", || {
        Ok(rig.shell_geometry("after-dock")? == docked)
    })?;

    check_background_report(&rig, window, terminal)?;

    fs::remove_file(rig.path("config/kade/config.lua"))?;
    assert_eq!(
        rig.resized_shell("panel-remove", Some(docked.size))?,
        initial
    );

    Ok(())
}

fn progress_bar(rig: &Rig, window: u64) -> Result<bool> {
    let image = rig.pixels(window)?;
    let bar = image.width().min(400) - 48;
    Ok(image
        .rows()
        .any(|row| row.filter(|pixel| pixel.0 == [0xf2, 0x9b, 0x73]).count() >= bar as usize))
}

fn check_background_report(rig: &Rig, window: u64, terminal: &HostTerminal) -> Result<()> {
    rig.write_config(
        r#"
        return {
            panels = {
                Build = {
                    width = 400,
                    open = true,
                    render = function(ctx)
                        for _, pane in ipairs(ctx.panes) do
                            if pane.activity == "blocked" and pane.detail == "Blocked · Ready?" then
                                return {{ type = "progress", text = "Build", value = 100 }}
                            end
                        end
                        return {}
                    end,
                },
            },
        }
    "#,
    )?;
    fixture::until("the build panel waits for a new report", || {
        Ok(!progress_bar(rig, window)? && rig.viewers()?.get(&terminal.pid) == Some(&0))
    })?;
    rig.cli(&[
        "send",
        "--submit",
        &terminal.name,
        r"printf '\033]7501;state=blocked:app=Build:msg=UmVhZHk/\007'",
    ])?;
    fixture::until("the latest report from a terminal with no viewer", || {
        progress_bar(rig, window)
    })?;
    assert_eq!(rig.viewers()?.get(&terminal.pid), Some(&0));

    Ok(())
}
