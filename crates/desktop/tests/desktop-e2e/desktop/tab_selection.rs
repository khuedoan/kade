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
