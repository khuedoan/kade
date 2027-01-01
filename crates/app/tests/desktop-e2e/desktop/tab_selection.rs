use super::Rig;
use crate::fixture;
use anyhow::{Context as _, Result, ensure};
use kade_protocol::WindowId;
use kade_protocol::api::window::{MoveDestination, MoveSource};
use nix::unistd::Pid;
use std::fs;

const RED: [u8; 3] = [145, 31, 18];
const GREEN: [u8; 3] = [16, 153, 91];
const BLUE: [u8; 3] = [12, 40, 163];
const GOLD: [u8; 3] = [130, 119, 18];
const MARKED: [u8; 3] = [0x39, 0x39, 0x39];

fn paint(rig: &Rig, [red, green, blue]: [u8; 3]) -> Result<Pid> {
    rig.cmd(&format!(r"printf '\033[48;2;{red};{green};{blue}m\033[2J'"))?;
    rig.shell_pid("the colored shell accepts input")
}

fn expect_overview(
    rig: &Rig,
    window: u64,
    order: [[u8; 3]; 4],
    selected: &[[u8; 3]],
) -> Result<()> {
    let expected = order.map(|color| (color, selected.contains(&color)));
    let mut observed = [([0; 3], false); 4];

    fixture::until(
        "the four live previews and their selection marks agree",
        || {
            let image = rig.pixels(window)?;

            observed = [
                (110, 18, 120),
                (680, 560, 120),
                (110, 18, 460),
                (680, 560, 460),
            ]
            .map(|(x, margin, y)| {
                (
                    (y - 40..y + 90)
                        .map(|row| image.get_pixel(x, row).0)
                        .find(|pixel| order.contains(pixel))
                        .unwrap_or_default(),
                    image.get_pixel(margin, y).0 == MARKED,
                )
            });

            Ok(observed == expected)
        },
    )
    .with_context(|| format!("Expected {expected:?}, saw {observed:?}"))
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_local_tab_selection() -> Result<()> {
    selection(false)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_hosted_tab_selection() -> Result<()> {
    selection(true)
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_move_across_main_reaches_the_host() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, _) = rig.open_host()?;
    let main = rig.pane_shell("the original shell")?;
    let first = main.pid;

    rig.display.keys(&["alt+t"])?;
    let second = rig.shell_pid("the next shell")?;
    ensure!(first != second);
    let id = fixture::wait("both tabs registered", fixture::WAIT, || {
        Ok(rig.host_tabs()?.get(1).map(|tab| tab.id))
    })?;

    rig.palette("Move tab earlier")?;
    fixture::until("the moved tab precedes Main on the host", || {
        let order = rig.host_tabs()?;
        Ok(order.len() == 2 && order[0].id == id && order[1].layout.blocks == [main.block])
    })?;
    rig.expect_shell(second, "the moved shell keeps focus")?;

    rig.display.keys(&["alt+2"])?;
    rig.expect_shell(first, "Main is now second")?;

    Ok(())
}

fn drag_selection(rig: &Rig, window: u64) -> Result<()> {
    let display = &rig.display;
    let drag_to_last = || -> Result<()> {
        display.move_pointer(window, 140, 170)?;
        display.press()?;
        display.move_pointer(window, 165, 180)?;
        display.move_pointer(window, 725, 490)?;
        display.move_pointer(window, 745, 510)?;
        fixture::until("the last preview accepts the group drop", || {
            Ok(rig.pixels(window)?.get_pixel(560, 515).0 == MARKED)
        })?;

        Ok(())
    };

    let arranged = [GREEN, GOLD, RED, BLUE];
    let marked = [GREEN, GOLD];

    for restore_during_drag in [false, true] {
        drag_to_last()?;
        display.keys(&["Home", "space"])?;
        expect_overview(rig, window, arranged, &[GOLD])?;

        if restore_during_drag {
            display.keys(&["space"])?;
            expect_overview(rig, window, arranged, &marked)?;
        }

        display.move_pointer(window, 745, 516)?;
        display.release()?;

        if restore_during_drag {
            display.keys(&["Home", "space"])?;
        }

        expect_overview(rig, window, arranged, &[GOLD])?;
        display.keys(&["Home", "space"])?;
        expect_overview(rig, window, arranged, &marked)?;
    }

    drag_to_last()?;
    display.release()?;
    expect_overview(rig, window, [RED, BLUE, GREEN, GOLD], &marked)
}

fn move_selection_between_sessions(rig: &Rig, last: Pid) -> Result<()> {
    let before = rig.host_tabs()?;
    let groups = rig.host_sessions()?;
    let release = groups.iter().find(|s| s.name == "Release").unwrap();
    let origin = before[0].session.context("missing initial session")?;
    let marked = [before[2].id, before[3].id];
    rig.display.keys(&["s"])?;
    rig.cmd("Release")?;
    fixture::until("only the marked tabs join Release", || {
        let all = rig.host_tabs()?;
        Ok(all.len() == 4
            && all.iter().all(|tab| {
                tab.session
                    == Some(if marked.contains(&tab.id) {
                        release.id
                    } else {
                        origin
                    })
            })
            && all
                .iter()
                .any(|t| t.id == marked[0] && t.layout.blocks.len() == 2))
    })?;
    rig.expect_shell(last, "the active terminal stays focused")?;
    for id in marked {
        rig.cli(&["window", "session", &origin.to_string(), &id.to_string()])?;
    }
    fixture::until("the window shows the original group", || {
        rig.saved_view(|view| (0..4).all(|n| view.session(n).is_some_and(|s| s.id == origin)))
    })?;
    Ok(())
}

fn selection(hosted: bool) -> Result<()> {
    let mut rig = Rig::try_new()?;
    let (_app, window) = if hosted {
        rig.start_host(None)?;
        rig.cli(&["session", "new", "Release"])?;
        rig.open_host()?
    } else {
        rig.open(&[])?
    };

    let display = &rig.display;
    display.resize(window, 1100, 700)?;
    rig.wait_for_host(
        window,
        if hosted {
            "Build machine"
        } else {
            "This computer"
        },
    )?;
    let first = paint(&rig, RED)?;

    display.keys(&["alt+t"])?;
    let split = paint(&rig, GREEN)?;
    rig.palette("Split right")?;
    let second = paint(&rig, GREEN)?;
    ensure!(split != second);

    display.keys(&["alt+t"])?;
    let third = paint(&rig, BLUE)?;
    display.keys(&["alt+t"])?;
    let last = paint(&rig, GOLD)?;

    display.keys(&[
        "alt+g", "Home", "Right", "space", "Right", "space", "alt+Left",
    ])?;
    expect_overview(&rig, window, [GREEN, BLUE, RED, GOLD], &[GREEN, BLUE])?;

    display.keys(&["ctrl+x", "alt+Right"])?;
    let original = [RED, GREEN, BLUE, GOLD];
    expect_overview(&rig, window, original, &[GREEN, BLUE])?;

    display.keys(&["Escape", "alt+4", "alt+g", "space"])?;
    expect_overview(&rig, window, original, &[GOLD])?;
    display.move_pointer(window, 790, 175)?;
    let marked = [GREEN, GOLD];
    display.control_click(|| expect_overview(&rig, window, original, &marked))?;

    for expected in [&[GOLD][..], &marked] {
        display.control_press()?;
        display.release()?;
        expect_overview(&rig, window, original, expected)?;
    }

    display.keys(&["alt+Left"])?;
    expect_overview(&rig, window, [GREEN, GOLD, RED, BLUE], &marked)?;
    let mode = if hosted { "hosted" } else { "local" };
    rig.screenshot(Some(window), &format!("{mode}-marked-tabs.png"))?;

    drag_selection(&rig, window)?;
    rig.screenshot(Some(window), &format!("{mode}-moved-tabs.png"))?;

    if hosted {
        move_selection_between_sessions(&rig, last)?;
    } else {
        display.keys(&["Escape"])?;
        rig.expect_shell(last, "the active terminal stays focused")?;
    }

    let order = if hosted { rig.host_tabs()? } else { Vec::new() };
    display.keys(&["alt+g", "Home", "space", "Down", "space"])?;
    expect_overview(&rig, window, [RED, BLUE, GREEN, GOLD], &[RED, GREEN])?;
    rig.screenshot(Some(window), &format!("{mode}-close-selection.png"))?;

    display.keys(&["Delete"])?;
    rig.wait_for_tabs(2)?;
    if hosted {
        fixture::until("one close hides the first and third tabs", || {
            Ok(rig.host_tabs()? == [order[1].clone(), order[3].clone()])
        })?;
    }

    display.keys(&["alt+1"])?;
    rig.expect_shell(third, "the third tab now comes first")?;
    display.keys(&["alt+2"])?;
    rig.expect_shell(last, "the last tab now comes second")?;
    rig.screenshot(Some(window), &format!("{mode}-closed-tabs.png"))?;

    rig.palette("Undo close")?;
    if hosted {
        let mut restored = order;
        for (index, tab) in restored.iter_mut().enumerate() {
            tab.focus.is_active = index == 0;
        }
        fixture::until(
            "undo restores order, session, split geometry and focus",
            || Ok(rig.host_tabs()? == restored),
        )?;
    }
    rig.expect_shell(first, "Undo focuses the first reopened tab")?;
    rig.screenshot(Some(window), &format!("{mode}-restored-tabs.png"))?;

    for (number, pid) in [(1, first), (2, third), (3, second), (4, last)] {
        display.keys(&[&format!("alt+{number}")])?;
        rig.expect_shell(pid, &format!("the restored tab {number} receives input"))?;
    }

    display.keys(&["alt+3", "alt+h"])?;
    rig.expect_shell(split, "the original left split accepts input")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_local_tab_close_with_undo_disabled_reaps_every_pty() -> Result<()> {
    let rig = Rig::try_new()?;
    let config = rig.path("config/kade");
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("config.lua"),
        "return {workspace={undo_seconds=0}}",
    )?;

    let (_app, _) = rig.open(&[])?;
    rig.shell_pid("the first terminal accepts input")?;
    rig.display.keys(&["alt+t"])?;
    rig.shell_pid("the second shell accepts input")?;
    rig.display.keys(&["alt+t"])?;
    let last = rig.shell_pid("the third shell accepts input")?;
    ensure!(rig.local_panes()?.len() == 3);

    rig.display
        .keys(&["alt+g", "Home", "space", "Right", "space", "Delete"])?;
    fixture::until("both selected helpers exit", || {
        Ok(rig.local_panes()?.len() == 1)
    })?;
    rig.expect_shell(last, "the unselected terminal remains active")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_undo_all_tabs_keeps_the_replacement_shell_separate() -> Result<()> {
    let rig = Rig::try_new()?;
    let config = rig.path("config/kade");
    fs::create_dir_all(&config)?;
    fs::write(
        config.join("config.lua"),
        r#"return {workspace={last_tab_action="new_terminal"}}"#,
    )?;

    let (_app, _) = rig.open(&[])?;
    let first = rig.shell_pid("the first tab is active")?;
    rig.display.keys(&["alt+t"])?;
    let second = rig.shell_pid("the second tab is active")?;
    rig.wait_for_tabs(2)?;

    rig.display
        .keys(&["alt+g", "Home", "space", "Right", "space", "Delete"])?;
    rig.wait_for_tabs(1)?;
    let replacement = rig.shell_pid("the replacement terminal is ready")?;
    ensure!(replacement != first && replacement != second);

    rig.palette("Undo close")?;
    rig.wait_for_tabs(3)?;
    rig.expect_shell(second, "the previous active tab has focus")?;

    for (key, pid) in [("alt+1", first), ("alt+2", second), ("alt+3", replacement)] {
        rig.display.keys(&[key])?;
        rig.expect_shell(pid, &format!("{key} selects the original terminal"))?;
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_tab_picker_follows_the_shell_during_host_reorder() -> Result<()> {
    pick_during_reorder(&["Return", "Escape"], |rig, window, main, target| {
        fixture::until("Main is active and the target is next", || {
            rig.saved_view(|view| {
                view.active_tab() == Some(main) && view.host_tab(1) == Some(target)
            })
        })?;
        let highlighted = |index: u32| {
            const FIRST_ROW_TOP: u32 = 99;
            const ROW_HEIGHT: u32 = 34;
            let mut strip = rig.display.geometry(window)?;
            strip.x += strip.width / 2 - 50;
            strip.y += FIRST_ROW_TOP + index * ROW_HEIGHT + 3;
            strip.width = 100;
            strip.height = 2;
            Ok(rig.display.pixels(strip)?.pixels().all(|p| p.0 == MARKED))
        };

        rig.display.send_key("alt+shift+w")?;
        fixture::until("the highlight on Main", || highlighted(0))?;
        rig.display.send_key("Down")?;
        fixture::until("the highlight on the target shell", || highlighted(1))
    })
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_overview_keeps_the_clicked_card_under_the_pointer() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    let display = &rig.display;
    display.resize(window, 1120, 720)?;

    paint(&rig, RED)?;
    display.keys(&["alt+t"])?;
    paint(&rig, GREEN)?;
    display.keys(&["alt+t"])?;
    let last = paint(&rig, BLUE)?;

    let last_row = |margin_y, selected| {
        let mut observed = None;
        fixture::wait("the last preview and selection", fixture::WAIT, || {
            let image = rig.pixels(window)?;

            let first = image.get_pixel(66, 135).0;
            let margin = image.get_pixel(18, margin_y).0;
            let last = (0..image.height()).find(|&y| image.get_pixel(66, y).0 == BLUE);
            observed = Some((image.dimensions(), first, margin, last));
            Ok(last.filter(|_| first == RED && (margin == MARKED) == selected))
        })
        .with_context(|| {
            format!("At y={margin_y}, expected selected={selected}. Saw (size, first, margin, last) {observed:?}")
        })
    };

    display.keys(&["alt+g"])?;
    let before = last_row(150, false)?;
    rig.screenshot(Some(window), "overview-open.png")?;

    display.move_pointer(window, 66, 150)?;
    let after = display.control_click(|| last_row(150, true))?;
    rig.screenshot(Some(window), "overview-mark.png")?;
    ensure!(
        before == after,
        "the last row moved from {before} to {after}"
    );
    display.keys(&["Escape"])?;

    display.resize(window, 580, 380)?;
    display.keys(&["alt+g", "Home"])?;
    let before = last_row(360, false)?;
    rig.screenshot(Some(window), "overview-partial.png")?;

    display.move_pointer(window, 66, 360)?;
    let after = display.control_click(|| last_row(360, true))?;
    rig.screenshot(Some(window), "overview-partial-mark.png")?;
    ensure!(
        before == after,
        "marking a partial row scrolled from {before} to {after}"
    );

    display.keys(&["q"])?;
    ensure!(
        last_row(360, true)? == before,
        "a key with no overview action scrolled the partial preview"
    );
    rig.screenshot(Some(window), "overview-unbound.png")?;

    display.keys(&["End"])?;
    fixture::until("keyboard navigation reveals the last preview", || {
        Ok(rig.pixels(window)?.get_pixel(66, before - 8).0 == BLUE)
    })?;
    rig.screenshot(Some(window), "overview-reveal.png")?;

    display.keys(&["Return"])?;
    rig.expect_shell(last, "Enter selects the last preview")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_overview_navigates_a_short_last_row_and_marks_only_selected_tabs() -> Result<()> {
    let rig = Rig::try_new()?;
    let (_app, window) = rig.open(&[])?;
    let display = &rig.display;
    display.resize(window, 1100, 700)?;

    let first = rig.shell_pid("the first tab is ready")?;
    display.keys(&["alt+t"])?;
    let second = rig.shell_pid("the second tab is ready")?;
    display.keys(&["alt+t"])?;
    let third = rig.shell_pid("the third tab is ready")?;

    display.keys(&["alt+g", "Up", "Return"])?;
    rig.expect_shell(first, "Up reaches the first column")?;
    display.keys(&["alt+g", "Right", "Down", "Return"])?;
    rig.expect_shell(third, "Down reaches the only tab on the last row")?;

    display.keys(&["alt+g", "Tab", "Return"])?;
    rig.expect_shell(first, "Tab wraps to the first tab")?;
    display.keys(&["alt+g", "shift+Tab", "Return"])?;
    rig.expect_shell(third, "Shift+Tab wraps to the last tab")?;

    let check = |expected| {
        fixture::until(
            "the saved mute and unread flags match the marked tabs",
            || rig.saved_view(|view| view.tab_flags().eq(expected)),
        )
    };

    let clear = (false, false);
    let muted = (true, false);
    let both = (true, true);
    display.keys(&["alt+g", "Home", "space", "End", "space", "m", "u"])?;
    check([both, clear, both])?;

    display.keys(&["space", "Left", "space", "m", "r"])?;
    check([muted, muted, both])?;
    display.keys(&["m"])?;
    check([clear, clear, both])?;

    display.keys(&["Return"])?;
    rig.expect_shell(second, "Enter goes to the highlighted tab")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_overview_follows_the_shell_during_host_reorder() -> Result<()> {
    pick_during_reorder(&["Return"], |rig, _, _, _| {
        rig.display.keys(&["alt+g", "Right"])
    })
}

fn pick_during_reorder(
    after_close: &[&str],
    pick: impl Fn(&Rig, u64, WindowId, WindowId) -> Result<()>,
) -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let main = rig.shell_pid("the main pane is ready")?;

    rig.display.keys(&["alt+t"])?;
    let chosen = rig.shell_pid("the first hosted pane is ready")?;
    rig.display.keys(&["alt+t"])?;
    let other = rig.shell_pid("the second hosted pane is ready")?;
    ensure!(chosen != other && chosen != main);

    let [main_tab, chosen_tab, other_tab] = rig
        .host_tabs()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Expected three tabs"))?;
    let pick_first_hosted = |target| {
        rig.display.keys(&["alt+1"])?;
        pick(&rig, window, main_tab.id, target)
    };

    let id = chosen_tab.id;
    pick_first_hosted(id)?;
    rig.cli(&["window", "move", &id.to_string()])?;
    wait_for_position(&rig, id, 2)?;

    rig.display.keys(&["Return"])?;
    let actual = rig.shell_pid("the selected pane receives the command")?;
    ensure!(
        actual == chosen,
        "Expected PID {chosen}, got {actual} (main {main}, other {other})"
    );

    pick_first_hosted(other_tab.id)?;
    rig.cli(&["window", "close", &other_tab.id.to_string()])?;
    rig.wait_for_tabs(2)?;
    rig.display.keys(after_close)?;
    rig.expect_shell(
        main,
        "Enter keeps the old focus after the selected row closes",
    )
}

fn wait_for_position(rig: &Rig, id: WindowId, index: usize) -> Result<()> {
    fixture::until(
        "the desktop applies the host reorder with the picker open",
        || rig.saved_view(|view| view.host_tab(index) == Some(id)),
    )
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_pane_move_retains_the_destination_during_host_reorder() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    rig.shell_pid("the first shell is ready")?;

    let next_tab = |description| {
        rig.display.keys(&["alt+t"])?;
        rig.shell_pid(description)
    };
    next_tab("the alternative destination is ready")?;
    let moving = next_tab("the source tab is ready")?;
    let [target, other, source] = rig
        .host_tabs()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Expected three tabs"))?;

    rig.palette("Move pane to tab")?;
    fixture::until("the first destination is selected", || {
        rig.picker_has_selection(window, 70)
    })?;

    rig.cli(&["window", "move", &target.id.to_string()])?;
    wait_for_position(&rig, target.id, 2)?;

    rig.display.keys(&["Return"])?;
    fixture::until("the original destination receives the pane", || {
        let tabs = rig.host_tabs()?;
        Ok(tabs.len() == 2
            && tabs.iter().any(|tab| tab == &other)
            && tabs.iter().any(|tab| {
                tab.id == target.id && tab.layout.blocks.contains(&source.layout.blocks[0])
            }))
    })?;
    rig.expect_shell(moving, "the moved shell keeps focus")?;

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_late_move_receipt_cannot_block_the_next_move_after_restart() -> Result<()> {
    use super::connection::Proxy;
    use kade_protocol::api::block::TerminalBinding;
    use kade_protocol::api::catalog::{Catalog, PlacementReceipt};
    use kade_protocol::api::request::{ApiRequest, BlockRequest};
    use kade_protocol::api::window::SplitPolicy::AutoBalance;
    use kade_protocol::frame;

    let mut rig = Rig::try_new()?;
    fixture::set(&mut rig.display.env, "KADE_RESUME", "1");
    rig.start_host(None)?;
    let _services = rig.enable_accessibility()?;
    let (_app, window) = rig.open_host()?;
    rig.shell_pid("the destination is ready")?;
    rig.display.keys(&["alt+t"])?;
    let moving = rig.pane_shell("the source shell is ready")?;

    let [mut destination, source] = rig
        .host_tabs()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Expected two tabs"))?;
    let catalog: Catalog = serde_json::from_str(&rig.cli(&["api", "catalog"])?)?;
    let process = catalog
        .process(&moving.terminal)
        .context("Source process closed")?;
    let mut version = catalog.version;
    version.revision += 1;

    rig.palette("Move pane to tab")?;
    rig.accessible(&["Find a tab…"])?;

    let proxy = Proxy::replace(rig.endpoint())?;
    rig.display.keys(&["Return"])?;
    let (mut client, command) = proxy.workspace_request()?;
    let ApiRequest::Block(BlockRequest::Move {
        pane,
        from: MoveSource::Window(from),
        to: MoveDestination::Split(split),
        ..
    }) = command
    else {
        anyhow::bail!("Expected a pane move")
    };

    assert_eq!(pane, process);
    assert_eq!(from, source.id);
    assert_eq!(split.id, destination.id);
    assert_eq!(split.ratio, None);

    destination.layout.blocks.push(moving.block);
    ensure!(
        destination
            .layout
            .tree
            .insert_split(0, 1, split.placement(), AutoBalance)
    );
    destination.validate()?;

    let receipt = PlacementReceipt {
        destination,
        version,
        terminal: TerminalBinding {
            name: moving.terminal,
            process,
        },
    };

    rig.host.as_mut().context("Missing host")?.stop()?;
    rig.start_host(None)?;
    rig.cli(&["window", "rename", &from.to_string(), "Restored"])?;
    rig.display.keys(&["alt+shift+w"])?;
    rig.accessible(&["Restored"])?;
    rig.display.keys(&["Escape"])?;
    rig.cli(&[
        "send",
        &source.layout.blocks[0].to_string(),
        "printf '\\033[48;2;12;207;123m                    \\033[0m\\n'\r",
    ])?;
    fixture::until("the restored pane reconnects", || {
        rig.has_color(window, [12, 207, 123], 1000)
    })?;
    let restored = rig.tab_shell(&source)?;
    assert_ne!(moving.pid, restored.pid);

    frame::write_frame(&mut client, b't', &serde_json::to_vec(&receipt)?)?;
    frame::write_frame(&mut client, b'x', &[])?;
    ensure!(
        fixture::readable(&client, 3000)?,
        "Move response was not consumed"
    );

    rig.palette("Move pane to tab")?;
    rig.accessible(&["Find a tab…"])?;
    rig.display.keys(&["Return"])?;
    fixture::until("the new host commits the next move", || {
        let tabs = rig.host_tabs()?;
        Ok(tabs.len() == 1
            && tabs[0].id == split.id
            && tabs[0].layout.blocks.contains(&restored.block))
    })?;
    rig.expect_shell(restored.pid, "the next move preserves the restored shell")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_follows_the_focused_pane_after_an_external_move() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, _window) = rig.open_host()?;
    let moving = rig.pane_shell("the source shell is ready")?;
    rig.display.keys(&["alt+t"])?;
    let target = rig.pane_shell("the destination shell is ready")?;
    let [source, destination] = rig
        .host_tabs()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Expected the source and destination"))?;
    rig.cli(&[
        "block",
        "move",
        &moving.terminal,
        &source.id.to_string(),
        &destination.id.to_string(),
        "right",
    ])?;
    rig.wait_for_tabs(1)?;
    assert_eq!(rig.pane_shell("the moved shell receives input")?, moving);
    rig.display.keys(&["alt+h"])?;
    assert_eq!(
        rig.pane_shell("the original destination still receives input")?,
        target
    );
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_external_pane_moves_preserve_the_shell_and_destination_focus() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    let main = rig.pane_shell("the main terminal is ready")?;

    rig.display.keys(&["alt+t"])?;
    let moving = rig.pane_shell("the source terminal is ready")?;
    rig.display.keys(&["alt+t"])?;
    let target = rig.pane_shell("the destination terminal is ready")?;

    let [_, source, destination] = rig
        .host_tabs()?
        .try_into()
        .map_err(|_| anyhow::anyhow!("Expected the initial tab, source and destination"))?;
    let move_pane = |from: WindowId, to: WindowId| {
        rig.cli(&[
            "block",
            "move",
            &moving.terminal,
            &from.to_string(),
            &to.to_string(),
            "right",
            "--keep-focus",
        ])
    };

    move_pane(source.id, destination.id)?;
    rig.wait_for_tabs(2)?;
    assert_eq!(
        rig.pane_shell("the existing destination keeps focus")?,
        target
    );

    rig.display.keys(&["alt+l"])?;
    assert_eq!(
        rig.pane_shell("the split keeps the original shell")?,
        moving
    );

    rig.cli(&["session", "new", "Elsewhere"])?;
    let foreign = rig.session_tab("Elsewhere")?;
    ensure!(move_pane(destination.id, foreign.id).is_err());
    ensure!(rig.pane_shell("a rejected transfer keeps the split")? == moving);
    let group = rig
        .host_sessions()?
        .into_iter()
        .find(|s| Some(s.id) == destination.session)
        .unwrap();
    let unopened = rig.session_tab(&group.name)?;
    move_pane(destination.id, unopened.id)?;
    fixture::until("only the attachment closes on the first desktop", || {
        Ok(rig.viewers()?.get(&moving.pid) == Some(&0)
            && rig.saved_view(|view| !view.contains(&moving.terminal))?)
    })?;
    assert_eq!(
        rig.pane_shell("focus returns to the remaining pane")?,
        target
    );

    rig.display.keys(&["alt+3"])?;
    let elsewhere = rig.tab_shell(&unopened)?;
    assert_ne!(elsewhere, moving);
    rig.display.keys(&["alt+l"])?;
    assert_eq!(
        rig.pane_shell("opening the tab reattaches the moved shell")?,
        moving
    );

    assert_eq!(paint(&rig, BLUE)?, moving.pid);
    let visible = || rig.has_color(window, BLUE, 500);
    fixture::until("the moving pane is visible in the third tab", visible)?;

    move_pane(unopened.id, destination.id)?;
    fixture::until("the moving pane leaves the third tab", || Ok(!visible()?))?;
    assert_eq!(
        rig.pane_shell("the current tab retains its own shell")?,
        elsewhere
    );

    rig.display.keys(&["alt+2"])?;
    assert_eq!(
        rig.pane_shell("the destination keeps its first pane")?,
        target
    );

    rig.display.keys(&["alt+l"])?;
    fixture::until("the focused split shows the returning shell", visible)?;
    assert_eq!(
        rig.pane_shell("the next split has the returning process")?,
        moving
    );

    rig.display.keys(&["alt+1"])?;
    assert_eq!(rig.pane_shell("the initial shell never moved")?, main);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_overview_keeps_focus_when_another_client_moves_the_highlighted_tab() -> Result<()> {
    let rig = Rig::with_host()?;
    let (_app, window) = rig.open_host()?;
    rig.shell_pid("the main shell is ready")?;

    rig.cli(&["session", "new", "Source"])?;
    rig.cli(&["session", "new", "Target"])?;
    let first = rig.session_tab("Source")?;
    let middle = rig.session_tab("Source")?;
    let last = rig.session_tab("Source")?;

    rig.pick_session(window, "Source")?;
    rig.tab_shell(&first)?;
    rig.display.keys(&["alt+2"])?;
    let moved = rig.tab_shell(&middle)?;
    assert_eq!(paint(&rig, GREEN)?, moved.pid);

    rig.display.keys(&["alt+3"])?;
    let active = rig.tab_shell(&last)?;
    rig.display.keys(&["alt+g", "Left"])?;
    let middle_visible = || rig.has_color(window, GREEN, 500);
    fixture::until("the middle preview is visible", middle_visible)?;

    rig.cli(&["window", "session", "Target", &middle.id.to_string()])?;
    fixture::until("the middle preview leaves the session", || {
        Ok(!middle_visible()?)
    })?;

    rig.display.keys(&["Return"])?;
    assert_eq!(
        rig.pane_shell("Enter keeps the active shell after the selected tab leaves")?,
        active
    );

    rig.pick_session(window, "Target")?;
    assert_eq!(rig.tab_shell(&middle)?, moved);

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_unopened_tab_actions_preserve_the_active_shell() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    rig.write_config("return {workspace={close_confirmation='always'}}")?;
    rig.start_host(None)?;
    let (_app, window) = rig.open_host()?;
    let d = &rig.display;
    d.resize(window, 1100, 700)?;
    let active = rig.pane_shell("original shell is ready")?;
    let tab = rig
        .host_tabs()?
        .into_iter()
        .next()
        .context("original tab")?;
    let original = tab.id;
    let session = rig
        .host_sessions()?
        .into_iter()
        .find(|session| Some(session.id) == tab.session)
        .context("the original tab has a session")?;
    let build = rig.session_tab(&session.name)?;
    let check = rig.session_tab(&session.name)?;
    let rows = || {
        fixture::wait(
            "three rows with the original tab selected",
            fixture::WAIT,
            || rig.sidebar_tabs::<3>(window, 0),
        )
    };
    let menu = |row: u32, action: &str| -> Result<()> {
        d.move_pointer(window, 80, row)?;
        d.right_click()?;
        rig.accessible(&[action, "press"])
    };

    menu(rows()?[1], "Rename tab")?;
    rig.accessible(&["Tab name…"])?;
    d.keys(&["ctrl+a"])?;
    rig.cmd("Review")?;
    fixture::until("the host renames the unopened tab", || {
        Ok(rig
            .host_tabs()?
            .iter()
            .any(|tab| tab.id == build.id && tab.layout.name == "Review"))
    })?;
    rig.accessible(&["Review"])?;
    let [_, from, to] = rows()?;
    d.move_pointer(window, 80, from)?;
    d.press()?;
    d.move_pointer(window, 110, from)?;
    d.move_pointer(window, 110, to)?;
    d.release()?;
    fixture::until("the unopened tabs exchange positions", || {
        Ok(rig
            .host_tabs()?
            .iter()
            .map(|tab| tab.id)
            .eq([original, check.id, build.id]))
    })?;

    rig.cli(&["session", "new", "Other"])?;
    rig.accessible(&["Other"])?;
    menu(rows()?[2], "Move to session…")?;
    rig.accessible(&["Find a session…"])?;
    rig.cmd("Other")?;
    fixture::until("the renamed tab moves to Other", || {
        Ok(rig
            .session_tabs("Other")?
            .iter()
            .map(|tab| tab.id)
            .eq([build.id]))
    })?;
    let viewers = rig.viewers()?;
    ensure!(viewers.len() == 3);
    for (pid, count) in viewers {
        assert_eq!(count, usize::from(pid == active.pid));
    }
    rig.expect_shell(active.pid, "editing other tabs keeps the original shell")?;

    rig.palette("Close other tabs")?;
    rig.accessible(&["Close tab?"])?;
    rig.accessible(&["Confirm"])?;
    ensure!(rig.host_tabs()?.len() == 3);
    d.keys(&["Tab", "Return"])?;
    fixture::until("only the other tab in the original session closes", || {
        let tabs = rig.host_tabs()?;
        Ok(tabs.len() == 2
            && tabs
                .iter()
                .all(|tab| tab.id == original || tab.id == build.id))
    })?;
    rig.expect_shell(active.pid, "the original shell still accepts input")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_close_confirmation_preserves_selection_and_undo() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    rig.write_config("return {workspace={close_confirmation='always'}}")?;
    rig.start_host(None)?;
    let (_app, window) = rig.open_host()?;
    rig.display.resize(window, 1100, 700)?;
    let first = rig.pane_shell("first shell is ready")?;
    rig.display.keys(&["alt+t"])?;
    let second = rig.pane_shell("second shell is ready")?;
    rig.display.keys(&["alt+t"])?;
    let last = rig.pane_shell("remaining shell is ready")?;
    let before = rig.host_tabs()?;
    ensure!(before.len() == 3);

    rig.display
        .keys(&["alt+g", "Home", "space", "Right", "space", "Delete"])?;
    rig.accessible(&["Close selected tabs?"])?;
    rig.accessible(&["Confirm"])?;
    assert_eq!(rig.host_tabs()?, before);
    rig.screenshot(Some(window), "close-review.png")?;

    let [x, y] = super::accessibility::leftmost(&rig, "Cancel")?;
    rig.display.move_pointer(window, x, y)?;
    rig.display.click()?;
    rig.accessible(&["Close selected tabs · Delete"])?;
    assert_eq!(rig.host_tabs()?, before);
    rig.screenshot(Some(window), "close-cancelled.png")?;

    rig.accessible(&["Close selected tabs · Delete", "press"])?;
    rig.accessible(&["Close selected tabs?"])?;
    rig.display.keys(&["Tab", "Return"])?;
    fixture::until("the original two marked tabs close together", || {
        Ok(rig.host_tabs()? == [before[2].clone()])
    })?;
    rig.expect_shell(last.pid, "the unmarked shell still receives input")?;
    rig.screenshot(Some(window), "close-confirmed.png")?;

    rig.palette("Undo close")?;
    fixture::until(
        "one undo restores the exact two marked tabs in order",
        || {
            Ok(rig
                .host_tabs()?
                .iter()
                .map(|tab| (tab.id, &tab.layout))
                .eq(before.iter().map(|tab| (tab.id, &tab.layout))))
        },
    )?;
    rig.expect_shell(first.pid, "Undo focuses the first restored shell")?;
    rig.display.keys(&["alt+2"])?;
    rig.expect_shell(second.pid, "the second restored shell receives input")?;
    rig.screenshot(Some(window), "close-undone.png")?;

    Ok(())
}
