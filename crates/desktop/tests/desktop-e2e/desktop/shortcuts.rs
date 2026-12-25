use super::Rig;
use crate::fixture;
use anyhow::{Result, ensure};
use std::time::Duration;
use std::{fs, thread};

fn faint_text(rig: &Rig, window: u64, faint: [u8; 3]) -> Result<()> {
    let block = r"\342\226\210";
    rig.cmd(&format!(
        r"printf '\033[38;2;240;60;0m{block}\033[2m{block}\033[22m{block}\033[0m\n'"
    ))?;

    fixture::until("normal, faint, normal text in the terminal", || {
        let pixels = rig.pixels(window)?;
        Ok(pixels.rows().any(|mut row| {
            [[240, 60, 0], faint, [240, 60, 0]]
                .into_iter()
                .all(|color| row.any(|pixel| pixel.0 == color))
        }))
    })
}

const SHORTCUTS: &str = r#"return {
    terminal = { font_size = 12 + 6, cell_width = 12, line_height = 24, cursor_style = "bar" },
    theme = { mode = "light", light = { background = '#fcf8ef', chrome = '#e0eaf5' } },
    workspace = { compact = true, pane_headers = false },
    shortcuts = {
        bindings = {
            ["ctrl+b > t"] = "window.new",
            ["alt+f"] = false,
            ["alt+p"] = false,
            ["ctrl+shift+p"] = "palette.open",
            ["alt+r"] = "mode.enter tabs",
            ["alt+d"] = "Record action",
            ["alt+j"] = "Ask for input",
        },
        modes = { tabs = { bindings = { n = "window.new", ["g > n"] = "window.new" } } },
    },
    actions = {
        ["Ask for input"] = {
            args = {
                format = {type = "string", choices = {"first","second"}},
                text = {type = "string", prompt = "Text to send"},
            },
            confirm = "Send to terminal?",
            run = function(ctx)
                return {send = ctx.args.format .. "-" .. ctx.args.text .. "\r"}
            end,
        },
        ["Record action"] = function(context)
            assert(context.pane ~= nil)
            return { send = "echo lua-action\r" }
        end,
    },
}"#;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_shortcuts() -> Result<()> {
    let rig = &Rig::try_new()?;
    let d = &rig.display;
    let (mut initial, window) = rig.open(&[])?;
    let default_size = rig.shell("default-cell-size", "\"$(stty size)\"", "default PTY size")?;
    let initial_size = d.geometry(window)?;
    faint_text(rig, window, [168, 48, 8])?;
    initial.stop()?;

    rig.write_config(SHORTCUTS)?;
    let (_app, window) = rig.open(&[])?;
    ensure!(d.geometry(window)?.width == initial_size.width);

    let configured_size = rig.shell(
        "config-cell-size",
        "\"$(stty size)\"",
        "configured PTY size",
    )?;
    ensure!(configured_size != default_size);

    let pixels = rig.pixels(window)?;
    ensure!(
        pixels.pixels().any(|pixel| pixel.0 == [0xfc, 0xf8, 0xef]),
        "Lua terminal background"
    );
    ensure!(
        pixels.pixels().any(|pixel| pixel.0 == [0xe0, 0xea, 0xf5]),
        "Lua sidebar color"
    );
    faint_text(rig, window, [244, 123, 80])?;

    d.keys(&["ctrl+equal"])?;
    fixture::until("larger text changes terminal size", || {
        Ok(rig.shell("larger-font", "\"$(stty size)\"", "larger font")? != configured_size)
    })?;
    let zoomed = rig.shell("zoomed", "\"$(stty size)\"", "zoomed PTY")?;

    rig.write_config(&SHORTCUTS.replace(
        r#"["alt+f"] = false,"#,
        r#"["alt+f"] = false, ["alt+s"] = false, ["alt+k"] = "Record action","#,
    ))?;
    thread::sleep(Duration::from_millis(850));
    rig.expect_line("echo lua-action", || d.keys(&["alt+k"]))?;
    ensure!(
        rig.shell(
            "still-zoomed",
            "\"$(stty size)\"",
            "zoom after shortcut reload"
        )? == zoomed
    );
    rig.expect_line("\x1bs\x1bS", || d.keys(&["alt+s", "alt+shift+s", "Return"]))?;

    d.keys(&["ctrl+0"])?;
    fixture::until("reset restores configured cell dimensions", || {
        Ok(rig.shell("reset-font", "\"$(stty size)\"", "font reset")? == configured_size)
    })?;

    rig.cmd("printf 'oldest_%s\\n' line; seq 1 100; printf 'newest_%s\\n' line")?;
    fixture::until(
        "select all copies retained history and the visible screen",
        || {
            d.keys(&["ctrl+shift+a", "ctrl+shift+c"])?;
            Ok(d.read_clipboard()
                .is_ok_and(|text| text.contains("oldest_line") && text.contains("newest_line")))
        },
    )?;

    rig.expect_line("second-answer", || {
        d.keys(&["alt+j", "Return", "Escape"])?;
        d.keys(&["alt+j", "Down", "Return"])?;
        rig.cmd("answer")?;
        d.keys(&["Down", "Return"])
    })?;

    rig.expect_line("echo lua-action", || d.keys(&["alt+d"]))?;
    rig.expect_line("echo lua-action", || {
        d.keys(&["ctrl+shift+p"])?;
        rig.cmd("Record action")
    })?;

    check_sequences(rig, window)?;
    check_reload(rig, &default_size)
}

fn check_sequences(rig: &Rig, window: u64) -> Result<()> {
    let d = &rig.display;
    let first = rig.shell_pid("original shortcut shell")?;
    let original = rig.local_panes()?;
    let shortcut_hint = || -> Result<bool> {
        let frame = rig.pixels(window)?;
        Ok(frame.get_pixel(32, frame.height() - 20).0 == [255; 3])
    };

    d.keys(&["ctrl+b", "t"])?;
    fixture::until("shortcut opens a new terminal", || {
        Ok(rig.local_panes()?.difference(&original).count() == 1)
    })?;
    let second = rig.shell_pid("shortcut selects the new shell")?;
    ensure!(second != first);

    d.keys(&["ctrl+shift+p"])?;
    d.keys(&["alt+p"])?;
    d.type_text("New tab", 8)?;
    rig.screenshot(Some(window), "configured-command-palette.png")?;
    d.keys(&["Return"])?;
    fixture::until("the palette opens another terminal", || {
        Ok(rig.local_panes()?.difference(&original).count() == 2)
    })?;
    let third = rig.shell_pid("unbound key leaves the palette open")?;
    ensure!(third != first && third != second);

    d.keys(&["ctrl+shift+p", "ctrl+shift+p"])?;
    rig.expect_shell(third, "custom shortcut closes the palette")?;

    rig.expect_line("\x1bft", || {
        d.keys(&["alt+f", "ctrl+b"])?;
        fixture::until("shortcut hint appears", shortcut_hint)?;
        fixture::until("shortcut hint expires", || Ok(!shortcut_hint()?))?;
        d.keys(&["t", "Return"])
    })?;

    let before = rig.local_panes()?;
    d.keys(&["alt+r", "g", "Escape", "n", "n", "Escape"])?;
    fixture::until(
        "mode survives a cancelled sequence and two commands",
        || Ok(rig.local_panes()?.difference(&before).count() == 2),
    )?;
    ensure!(rig.shell_pid("escape returns to terminal input")? != third);

    Ok(())
}

fn check_reload(rig: &Rig, default_size: &str) -> Result<()> {
    use std::os::unix::fs::symlink;

    let size = rig.shell("before-reload", "\"$(stty size)\"", "PTY before reload")?;

    rig.write_config(
        r#"return {
        terminal = { cell_width = 16, line_height = 30 },
        shortcuts = { bindings = { ["alt+d"] = "Check reload" } },
        actions = { ["Check reload"] = {
            args = { value = { type = "integer", default = 42 } },
            run = function(ctx) return { send = "reload-" .. ctx.args.value .. "\r" } end,
        } },
    }"#,
    )?;

    fixture::until("reload resizes an existing PTY", || {
        Ok(rig.shell("after-reload", "\"$(stty size)\"", "PTY after reload")? != size)
    })?;
    let verify_action = || rig.expect_line("reload-42", || rig.display.keys(&["alt+d"]));
    verify_action()?;

    rig.write_config(r#"return { shortcuts = { bindings = { ["alt+d"] = "Missing" } } }"#)?;
    thread::sleep(Duration::from_millis(850));
    verify_action()?;

    let config = rig.path("config/kade/config.lua");
    fs::remove_file(&config)?;
    fixture::until("removing the file restores default metrics", || {
        Ok(rig.shell("reset-reload", "\"$(stty size)\"", "PTY after reset")? == default_size)
    })?;

    let target = rig.path("config/local.lua");
    symlink("../local.lua", &config)?;
    fs::write(&target, SHORTCUTS)?;
    fixture::until("the recreated link loads a new configuration", || {
        Ok(rig.shell("from-link", "\"$(stty size)\"", "PTY after recreation")? != default_size)
    })?;

    let saved = target.with_extension("tmp");
    fs::write(&saved, "return {}")?;
    fs::rename(saved, target)?;
    fixture::until(
        "an atomic save to the link target restores default metrics",
        || {
            Ok(
                rig.shell("swap-target", "\"$(stty size)\"", "PTY after target swap")?
                    == default_size,
            )
        },
    )?;
    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_action_prompt_defaults() -> Result<()> {
    let rig = Rig::try_new()?;
    let filter = format!("{}rust", "web ".repeat(255));
    rig.write_config(
        &r#"return {
        shortcuts = { bindings = { ["alt+j"] = "Run checks" } },
        actions = { ["Run checks"] = {
            args = {
                checks = { type = "string", multiple = true, value = "FILTER",
                    choices = {"rust-cli", "rust-web", { id = "docs", selected = true }} },
                note = { type = "string", prompt = "Note", default = "replace this" },
            },
            run = function(ctx)
                local checks = ctx.args.checks
                return {send = checks[1] .. "," .. checks[2] .. ":" .. ctx.args.note .. "\r"}
            end,
        } },
    }"#
        .replace("FILTER", &filter),
    )?;

    let (_app, _) = rig.open(&[])?;
    rig.expect_line("rust-web,docs:ok", || {
        rig.display.keys(&["alt+j", "Return", "ctrl+Return"])?;
        rig.cmd("ok")
    })
}
