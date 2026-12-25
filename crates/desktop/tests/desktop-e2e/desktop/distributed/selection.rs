use super::{Rig, Route, fixture, publish};
use anyhow::{Context as _, Result, ensure};
use kade_protocol::api::window::WindowView;
use kade_protocol::terminal::PaneController;

fn synced(
    desk: &Rig,
    laptop: &Rig,
    description: &str,
    expected: impl Fn(&WindowView) -> bool,
) -> Result<WindowView> {
    fixture::wait(description, fixture::WAIT, || {
        let Some(active) = desk.host_tabs()?.into_iter().find(|w| w.focus.is_active) else {
            return Ok(None);
        };
        if !expected(&active) {
            return Ok(None);
        }
        for device in [desk, laptop] {
            if !device.saved_view(|view| {
                view.active_tab() == Some(active.id)
                    && view
                        .structure
                        .windows
                        .iter()
                        .any(|w| w.id == active.id && w.focus == active.focus)
            })? {
                return Ok(None);
            }
        }
        Ok(Some(active))
    })
}

#[test]
#[ignore = "requires two private displays and three network stacks"]
fn iroh_selection() -> Result<()> {
    let route = Route::direct()?;
    let network = route.second_client()?;
    let mut desk = Rig::with_test_renderer()?;
    let laptop = Rig::with_test_renderer()?;
    laptop.write_config("return {workspace = {dim_unfocused = false}}")?;
    desk.start_host(Some(&route))?;
    let (_publisher, address) = publish(&route, &desk, &[&desk, &laptop])?;
    let args = ["--iroh", &address];
    let (_writer, _) = desk.open(&args)?;
    let pid = desk.shell_pid("typing into the main shell")?;
    desk.palette("Take pane control")?;
    let controller = fixture::wait("explicit input control", fixture::WAIT, || {
        Ok(desk
            .control_status()?
            .controller
            .filter(|c| matches!(c, PaneController::Explicit { .. })))
    })?;
    let open = || {
        laptop.open_command(
            network
                .command(&laptop.display.env, &fixture::bin("kade-desktop")?)
                .args(args),
        )
    };
    let (reader, window) = open()?;
    let main = synced(&desk, &laptop, "first active window", |_| true)?;
    let left = main.focus.focused_block_id;
    desk.palette("Split pane right")?;
    let split = synced(&desk, &laptop, "focus the new block", |w| {
        w.id == main.id && w.layout.blocks.len() == 2 && w.focus.focused_block_id != left
    })?;
    let right = split.focus.focused_block_id;
    desk.cmd(r"printf '\033[48;2;12;207;123m          \033[0m\n'")?;
    let marker = |window| laptop.has_color(window, [12, 207, 123], 100);
    fixture::until("right block visible on laptop", || marker(window))?;
    laptop.display.keys(&["alt+h"])?;
    synced(&desk, &laptop, "laptop selects the left block", |w| {
        w.focus.focused_block_id == left
    })?;
    let status = desk.control_status()?;
    ensure!(
        status.controller == Some(controller) && status.waiting.is_empty(),
        "Selecting a block took control: {status:?}"
    );
    desk.expect_shell(pid, "input still reaches the main shell")?;
    desk.display.keys(&["alt+f"])?;
    let zoomed = synced(&desk, &laptop, "zoom follows focus", |w| {
        w.focus.zoomed_block_id == Some(left)
    })?;
    fixture::until("zoom hides the other block", || Ok(!marker(window)?))?;
    drop(reader);
    let (_reader, window) = open()?;
    synced(&desk, &laptop, "reopen the zoomed block", |w| {
        w.focus == zoomed.focus
    })?;
    ensure!(!marker(window)?, "Reopening lost the zoom");
    laptop.display.keys(&["alt+f"])?;
    synced(&desk, &laptop, "restore both blocks", |w| {
        w.focus.zoomed_block_id.is_none()
    })?;
    fixture::until("restore displays the right block", || marker(window))?;
    desk.display.keys(&["alt+l"])?;
    synced(&desk, &laptop, "focus the right block", |w| {
        w.focus.focused_block_id == right
    })?;
    desk.display.keys(&["alt+t"])?;
    let new = synced(&desk, &laptop, "follow the new window", |w| w.id != main.id)?;
    ensure!(new.session == main.session);
    fixture::until("switching windows hides the split", || Ok(!marker(window)?))?;
    laptop.display.keys(&["alt+1"])?;
    synced(&desk, &laptop, "restore earlier window and focus", |w| {
        w.id == main.id && w.focus.focused_block_id == right
    })?;
    fixture::until("earlier window is visible again", || marker(window))
        .context("The active window must match the rendered window")
}
