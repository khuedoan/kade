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

fn mark(rig: &Rig, color: u32) -> Result<()> {
    rig.cmd(&format!(
        "set -- $(stty size); cols=$(($2-1)); printf '\\033[48;2;{};{};{}m\\033[2J\\033[H\\033[?25l'; for row in $(seq 24); do printf '%*s\\r\\n' \"$cols\" ''; done; IFS= read -r value",
        color >> 16,
        (color >> 8) & 255,
        color & 255,
    ))
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_visible_tab_transitions() -> Result<()> {
    use std::fs;
    use std::time::{Duration, Instant};

    for hosted in [false, true] {
        let rig = if hosted {
            Rig::with_host()?
        } else {
            Rig::with_render_node(None)?
        };

        let config = rig.path("config/kade");
        fs::create_dir_all(&config)?;
        fs::write(
            config.join("config.lua"),
            r#"return {shortcuts={bindings={
            ["alt+d"]="window.close", ["alt+u"]="workspace.undo",
        }}}"#,
        )?;

        let d = &rig.display;
        d.set_refresh_rate(super::HZ)?;
        let (_app, window) = if hosted {
            rig.open_host()?
        } else {
            rig.open(&[])?
        };
        d.resize(window, 1120, 720)?;

        let tile = area(d.geometry(window)?, 420, 130, 32, 8);
        let mut capture = Capture::connect(&d.socket_path())?;

        let first = rig.shell_pid("first shell")?;
        mark(&rig, LEFT)?;
        capture.wait_for(tile, has(LEFT))?;

        d.keys(&["alt+t"])?;
        let second = rig.shell_pid("second shell")?;
        ensure!(second != first);
        mark(&rig, RIGHT)?;
        capture.wait_for(tile, has(RIGHT))?;

        let mut transition = |key: &str, old, new| -> Result<()> {
            let deadline = Instant::now() + Duration::from_secs(3);
            d.send_key(key)?;

            loop {
                let (_, colors) = capture.sample(tile, deadline)?;
                if colors.iter().all(|&color| color == new) {
                    return Ok(());
                }

                ensure!(
                    colors.iter().all(|&color| color == old),
                    "Lost terminal content during {key}, hosted={hosted}, first pixel #{:06x}",
                    colors[0]
                );
            }
        };

        for _ in 0..3 {
            transition("alt+bracketleft", RIGHT, LEFT)?;
            transition("alt+bracketright", LEFT, RIGHT)?;
        }

        transition("alt+d", RIGHT, LEFT)?;
        transition("alt+u", LEFT, RIGHT)?;

        d.keys(&["Return"])?;
        rig.expect_shell(second, "restored shell")?;
    }

    Ok(())
}

fn workspace(bench: &mut Bench<'_>) -> Result<()> {
    let rig = bench.rig;
    let d = &rig.display;

    let initial = bench.rect()?;
    d.resize(bench.window, initial.width, 540)?;
    let rect = bench.rect()?;

    let main = rig.shell_pid("first pane is ready")?;
    mark(rig, LEFT)?;
    let right = pixel(rect, 800, 110);

    for (name, key) in [("open split pane", "alt+Return"), ("open new tab", "alt+t")] {
        bench.measure(
            (name, Trigger::Key),
            right,
            has(LEFT),
            has(DARK.canvas),
            || d.send_key(key),
            || {
                let pid = rig.shell_pid("new shell is ready")?;
                ensure!(pid != main, "{name} did not focus a new shell");
                rig.cmd("exit")
            },
        )?;
    }

    let prepare_exit = || -> Result<()> {
        d.keys(&["alt+Return"])?;
        let pid = rig.shell_pid("pane to exit is ready")?;
        ensure!(pid != main);
        d.type_text("exit", 0)
    };

    prepare_exit()?;
    bench.measure(
        ("return to pane after shell exits", Trigger::HostReply),
        right,
        has(DARK.canvas),
        has(LEFT),
        || d.send_key("Return"),
        prepare_exit,
    )?;
    d.send_key("Return")?;
    bench.capture.wait_for(right, has(LEFT))?;

    d.keys(&["alt+Return"])?;
    let second = rig.shell_pid("second pane is ready")?;
    ensure!(main != second);
    mark(rig, RIGHT)?;

    d.keys(&["alt+h", "ctrl+c"])?;
    mark(rig, LEFT)?;
    d.keys(&["alt+l"])?;

    let left = pixel(rect, 350, 110);
    bench.measure(
        ("focus adjacent pane", Trigger::Key),
        left,
        lacks(LEFT),
        has(LEFT),
        || d.send_key("alt+h"),
        || d.send_key("alt+l"),
    )?;

    bench.measure(
        ("zoom pane", Trigger::Key),
        left,
        lacks(RIGHT),
        has(RIGHT),
        || d.send_key("alt+f"),
        || d.send_key("alt+f"),
    )?;

    d.keys(&["alt+t"])?;
    let tab = rig.shell_pid("new tab is ready")?;
    ensure!(tab != main && tab != second);
    mark(rig, LEFT)?;

    bench.measure(
        ("switch to existing tab", Trigger::Key),
        right,
        has(LEFT),
        has(RIGHT),
        || d.send_key("alt+bracketleft"),
        || d.send_key("alt+bracketright"),
    )?;
    d.keys(&["alt+bracketleft"])?;

    bench.capture.wait_for(right, has(RIGHT))?;
    resize_divider(bench, rect)?;

    let rail = pixel(rect, rect.width / 2 - 120, rect.height - 20);
    let window = bench.window;
    bench.measure(
        ("resize into narrow layout", Trigger::Configure),
        rail,
        lacks(DARK.chrome),
        has(DARK.chrome),
        || d.resize(window, 570, rect.height),
        || d.resize(window, rect.width, rect.height),
    )?;

    d.resize(window, initial.width, initial.height)
}

fn resize_divider(bench: &mut Bench<'_>, rect: Rect) -> Result<()> {
    let d = &bench.rig.display;
    let divider = u32::midpoint(rect.width, kade_desktop::WORKSPACE_SIDEBAR_WIDTH as u32);
    let destination = divider + 83;
    let original = pixel(rect, divider, 110);
    let moved = pixel(rect, destination, 110);

    bench.capture.wait_for(original, has(DARK.chrome))?;
    d.move_pointer_in(rect, divider, 280)?;
    bench
        .capture
        .wait_for(original, has(DARK.chrome))
        .context("neutral divider on hover")?;

    d.press()?;
    bench.measure(
        ("drag divider", Trigger::Motion { sent: 1 }),
        moved,
        lacks(DARK.chrome),
        has(DARK.chrome),
        || d.move_pointer_in(rect, destination, 280),
        || d.move_pointer_in(rect, divider, 280),
    )?;
    let path = [divider + 42, divider + 12, destination];
    let strip = area(
        rect,
        divider,
        110,
        i32::try_from(destination - divider + 1)?,
        1,
    );
    bench.measure(
        ("reverse divider drag", Trigger::Motion { sent: path.len() }),
        strip,
        |row| row[0] == DARK.chrome,
        |row| row[0] != DARK.chrome && row.last() == Some(&DARK.chrome),
        || {
            for x in path {
                d.move_pointer_in(rect, x, 280)?;
            }
            Ok(())
        },
        || d.move_pointer_in(rect, divider, 280),
    )?;
    d.release()?;

    let mut reset = Capture::connect(&d.socket_path())?;
    bench.measure(
        ("drag and release divider", Trigger::DragAndRelease),
        moved,
        lacks(DARK.chrome),
        has(DARK.chrome),
        || {
            d.press()?;
            d.move_pointer_in(rect, destination, 280)?;
            d.release()
        },
        || {
            d.move_pointer_in(rect, divider, 280)?;
            reset
                .wait_for(moved, has(DARK.chrome))
                .context("committed pane gap")?;

            d.move_pointer_in(rect, destination, 280)?;
            d.press()?;
            d.move_pointer_in(rect, divider, 280)?;
            d.release()
        },
    )?;

    bench
        .capture
        .wait_for(original, has(DARK.chrome))
        .context("neutral divider after release")?;

    for (x, gap) in [(destination, moved), (divider, original)] {
        d.press()?;
        d.move_pointer_in(rect, x, 280)?;
        bench.capture.wait_for(gap, has(DARK.chrome))?;
        d.release()?;
    }

    d.move_pointer_in(rect, destination, 280)?;
    bench
        .capture
        .wait_for(original, has(DARK.chrome))
        .context("quick second drag back to center")?;

    Ok(())
}

fn busy(bench: &mut Bench<'_>) -> Result<()> {
    let rig = bench.rig;
    let d = &rig.display;

    d.keys(&["alt+t"])?;
    let started = rig.path("frame-output-started");
    let finished = rig.path("frame-output-finished");

    // Linux updates wchar after a write completes. Split large writes into 4 KiB chunks.
    rig.cmd(&format!(
        "yes 'sustained terminal output' | timeout 90s sh -c 'echo $$ > \"$1\"; exec dd bs=4096 status=none' sh {}; touch {}",
        fixture::shell_path(&started),
        fixture::shell_path(&finished),
    ))?;

    let producer = Pid::from_raw(
        fixture::nonempty(&started, "PTY output producer started")?
            .trim()
            .parse()?,
    );
    let written = || -> Result<u64> {
        let io = fs::read_to_string(format!("/proc/{producer}/io"))?;
        let bytes = io
            .lines()
            .find_map(|line| line.strip_prefix("wchar: "))
            .context("Missing PTY producer byte count")?;
        Ok(bytes.parse()?)
    };

    let measured = (|| -> Result<()> {
        for (name, key) in [("pane picker", "alt+o"), ("command palette", "alt+p")] {
            let before = written()?;
            menu(bench, &format!("{name} during sustained output"), key)?;
            ensure!(written()? > before, "No PTY output during {name}");
        }

        Ok(())
    })();

    fixture::stop_output(producer, measured)?;
    fixture::until("PTY output producer stopped", || Ok(finished.exists()))?;

    Ok(())
}
