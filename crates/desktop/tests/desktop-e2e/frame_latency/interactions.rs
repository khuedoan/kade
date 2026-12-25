use super::{Bench, Capture, Region, Rig, Trigger};
use crate::fixture;
use crate::wayland::Rect;
use anyhow::{Context as _, Result, ensure};
use kade_config::theme::DARK;
use kade_desktop::sidebar_colors;
use nix::unistd::Pid;
use std::fs;

const LEFT: u32 = 0x31_5d_7b;
const RIGHT: u32 = 0x81_5c_3d;
const TERMINAL_SELECTION: u32 = 0x45_41_3e_u32;

pub(super) fn run(group: &str, bench: &mut Bench<'_>) -> Result<()> {
    match group {
        "chrome" => chrome(bench),
        "terminal" => terminal(bench),
        "workspace" => workspace(bench),
        "busy" => busy(bench),
        _ => unreachable!(),
    }
}

const QUERY: u32 = 0x3b_3a_3a;

fn pixel(rect: Rect, x: u32, y: u32) -> Region {
    area(rect, x, y, 1, 1)
}

fn area(rect: Rect, x: u32, y: u32, width: i32, height: i32) -> Region {
    Region {
        x: i32::try_from(rect.x + x).expect("capture x coordinate fits the display"),
        y: i32::try_from(rect.y + y).expect("capture y coordinate fits the display"),
        width,
        height,
    }
}

fn has(color: u32) -> impl Fn(&[u32]) -> bool {
    move |colors| colors.contains(&color)
}

fn lacks(color: u32) -> impl Fn(&[u32]) -> bool {
    move |colors| !colors.contains(&color)
}

fn menu(bench: &mut Bench<'_>, name: &str, key: &str) -> Result<()> {
    let rect = bench.rect()?;
    let d = &bench.rig.display;

    bench.measure(
        (name, Trigger::Key),
        pixel(rect, rect.width / 2 + 170, 56),
        lacks(DARK.surface),
        has(DARK.surface),
        || d.send_key(key),
        || d.send_key("Escape"),
    )
}

fn chrome(bench: &mut Bench<'_>) -> Result<()> {
    for (name, key) in [
        ("command palette", "alt+p"),
        ("pane picker", "alt+o"),
        ("tab picker", "alt+shift+w"),
        ("activity", "alt+a"),
    ] {
        menu(bench, name, key)?;
    }

    let rect = bench.rect()?;
    let d = &bench.rig.display;
    let query = area(rect, rect.width / 2 - 140, 64, 92, 24);
    bench.measure(
        ("open palette and type", Trigger::KeyThenText),
        query,
        lacks(QUERY),
        |colors| colors.iter().all(|&c| c == QUERY),
        || {
            d.send_key("alt+p")?;
            d.send_key("m")
        },
        || d.send_key("Escape"),
    )?;

    d.keys(&["alt+p"])?;
    bench.measure(
        ("palette query edit", Trigger::Key),
        query,
        |colors| colors.contains(&QUERY) && colors.iter().any(|&c| c != QUERY),
        |colors| colors.iter().all(|&c| c == QUERY),
        || d.send_key("m"),
        || d.send_key("BackSpace"),
    )?;

    bench.measure(
        ("dismiss palette", Trigger::Key),
        pixel(rect, rect.width / 2 + 170, 56),
        has(DARK.surface),
        lacks(DARK.surface),
        || d.send_key("Escape"),
        || d.send_key("alt+p"),
    )?;
    d.keys(&["Escape"])?;

    let sidebar = pixel(rect, 75, 280);
    let background = sidebar_colors(DARK).chrome;
    bench.measure(
        ("hide sidebar", Trigger::Key),
        sidebar,
        has(background),
        has(DARK.canvas),
        || d.send_key("alt+s"),
        || d.send_key("alt+s"),
    )?;

    bench.measure(
        ("enter Focus Mode", Trigger::Key),
        sidebar,
        has(background),
        has(DARK.canvas),
        || d.send_key("alt+z"),
        || d.send_key("alt+z"),
    )?;

    bench.measure(
        ("open terminal find bar", Trigger::Key),
        area(rect, rect.width - 270, 12, 12, 56),
        lacks(DARK.chrome),
        has(DARK.chrome),
        || d.send_key("ctrl+shift+f"),
        || d.send_key("Escape"),
    )?;

    d.move_pointer_in(rect, 56, 22)?;
    bench.measure(
        ("pointer press on sidebar button", Trigger::Press),
        sidebar,
        has(background),
        has(DARK.canvas),
        || d.press(),
        || {
            d.release()?;
            d.send_key("alt+s")
        },
    )?;

    Ok(())
}

fn terminal(bench: &mut Bench<'_>) -> Result<()> {
    let rig = bench.rig;
    let d = &rig.display;
    d.keys(&["alt+z"])?;
    let rect = bench.rect()?;

    let echoed = rig.path("latency-echo");
    rig.cmd(&format!(
        r#"printf '\033[2J\033[?25l\033[1;15H\033[48;2;49;93;123m  \033[0m\033[H'; IFS= read -r value; printf '%s' "$value" > {}"#,
        fixture::shell_path(&echoed),
    ))?;

    bench
        .capture
        .wait_for(area(rect, 55, 8, 210, 20), has(LEFT))?;

    let first_cell = area(rect, 6, 8, 15, 20);
    bench.measure(
        ("local PTY key echo", Trigger::HostReply),
        first_cell,
        |colors| colors.iter().all(|&color| color == DARK.canvas),
        |colors| colors.iter().any(|&color| color != DARK.canvas),
        || d.send_key("m"),
        || d.send_key("BackSpace"),
    )?;

    d.write_clipboard("echo")?;
    let tail = area(rect, 25, 8, 16, 20);
    bench.measure(
        ("local PTY paste echo", Trigger::HostReply),
        tail,
        |colors| colors.iter().all(|&color| color == DARK.canvas),
        |colors| colors.iter().any(|&color| color != DARK.canvas),
        || d.send_key("ctrl+shift+v"),
        || d.keys_with_delay(&["BackSpace", "BackSpace", "BackSpace", "BackSpace"], 0),
    )?;

    d.keys(&["m", "Return"])?;
    ensure!(fixture::nonempty(&echoed, "terminal input arrived")? == "m");

    rig.cmd(
        r"printf '\033[2J\033[Hselection marker\033[48;2;129;92;61m  \033[0m'; IFS= read -r value",
    )?;
    bench
        .capture
        .wait_for(area(rect, 6, 8, 270, 20), has(RIGHT))?;

    d.move_pointer_in(rect, 9, 12)?;
    let selection = area(rect, 14, 7, 55, 18);
    bench.measure(
        ("terminal selection drag", Trigger::Select),
        selection,
        lacks(TERMINAL_SELECTION),
        has(TERMINAL_SELECTION),
        || {
            d.press()?;
            d.move_pointer_in(rect, 95, 12)
        },
        || {
            d.release()?;
            d.move_pointer_in(rect, 9, 12)?;
            d.send_key("BackSpace")
        },
    )?;
    d.keys(&["ctrl+c"])?;

    rig.cmd(r"printf '\033[?25l\033[48;2;49;93;123m'; yes 'history row' | head -n 800; printf '\033[48;2;129;92;61m'; yes 'latest row' | head -n 60; printf '\033[0m'; IFS= read -r value")?;
    d.move_pointer_in(rect, 150, 120)?;
    bench.measure(
        ("scrollback wheel", Trigger::Scroll),
        area(rect, 6, 6, 100, 29),
        has(RIGHT),
        has(LEFT),
        || d.scroll_vertical(-3_000.0),
        || d.scroll_vertical(3_000.0),
    )?;
    d.keys(&["ctrl+c"])?;

    let plain = r"printf '\033[?25l\033[48;2;129;92;61m'; yes 'history row' | head -n 80; printf '\033[48;2;49;93;123m\033[2J\033[H\033[0m'; IFS= read -r value";
    let log = concat!(
        r#"printf '\033[?25l\033[48;2;49;93;123m'; yes '           history' | head -n 80; "#,
        r#"printf '\033[0m\033[2J\033[H'; rows=$(stty size); for row in $(seq "${rows% *}" -1 1); do "#,
        r#"printf '\033[%d;1H\033[48;2;129;92;61m          \033[0m\033[36m%03d\033[0m  compile  atlas / terminal    \033[32mok\033[0m' "$row" "$row"; "#,
        r#"done; IFS= read -r value"#,
    );

    for (name, command, ready) in [
        ("partial row scroll", plain, LEFT),
        ("partial scroll through a colored log", log, RIGHT),
    ] {
        rig.cmd(command)?;

        bench.measure(
            (name, Trigger::Scroll),
            area(rect, 16, 8, 45, 18),
            has(ready),
            |colors| colors.contains(&LEFT) && colors.contains(&RIGHT),
            || d.scroll_vertical(-2.0),
            || d.scroll_vertical(2.0),
        )?;
        d.keys(&["ctrl+c"])?;
    }

    d.keys(&["alt+z"])
}
