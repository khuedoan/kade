use super::SettingsView;
use crate::scene;
use crate::settings::Input;
use anyhow::{Context as _, Result};
use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};
use kade_config::theme::{Appearance, Theme, ThemeMode};
use std::fs;
use std::path::Path;
use std::time::Duration;

fn refresh(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

#[gpui::test]
fn settings_search_record_and_save_use_the_view_controls(cx: &mut TestAppContext) {
    exercise_controls(cx).expect("settings controls work");
}

fn exercise_controls(cx: &mut TestAppContext) -> Result<()> {
    cx.update(scene::prepare);
    let dir = tempfile::tempdir()?;
    let lua = "return {terminal = {font_size = 15}}";
    fs::write(dir.path().join("config.lua"), lua)?;
    let directory = dir.path().to_owned();
    let root = cx.open_window(size(px(880.), px(676.)), |window, cx| {
        SettingsView::new(
            directory,
            Err(anyhow::anyhow!("Test registration unavailable.")),
            window,
            cx,
        )
    });
    let mut cx = VisualTestContext::from_window(root.into(), cx);
    refresh(&mut cx);

    let search = cx.debug_bounds("settings-search").context("search field")?;
    let preview = cx
        .debug_bounds("settings-terminal-preview")
        .context("preview")?;
    let form = cx.debug_bounds("settings-form").context("form column")?;
    assert!(
        preview.left() > form.right(),
        "preview sits beside the form"
    );
    let save = cx.debug_bounds("settings-save").context("save button")?;
    assert!(
        save.top() > preview.bottom(),
        "save is below the form and preview"
    );

    cx.simulate_click(search.center(), Modifiers::default());
    cx.simulate_keystrokes("w i n d o w . n e w");
    refresh(&mut cx);
    let record = cx
        .debug_bounds("settings-record-window.new")
        .context("matching shortcut")?;
    assert!(
        cx.debug_bounds("settings-record-app.quit").is_none(),
        "search hides unrelated actions"
    );
    cx.simulate_click(record.center(), Modifiers::default());
    refresh(&mut cx);
    cx.simulate_keystrokes("ctrl-f12");
    refresh(&mut cx);

    assert!(
        !dir.path().join("desktop-settings.json").exists(),
        "recording stays in the draft until save"
    );
    let save = cx
        .debug_bounds("settings-save")
        .context("updated save button")?;
    cx.simulate_click(save.center(), Modifiers::default());
    refresh(&mut cx);
    let (config, shortcuts) = Input::read(dir.path())?.parse()?;
    assert_eq!(
        config.terminal.font_size,
        Some(15),
        "the active Lua font is preserved"
    );
    assert_eq!(
        shortcuts.hint("window.new"),
        "ctrl+f12",
        "the recorded shortcut persists"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("config.lua"))?,
        lua,
        "save keeps the Lua bytes"
    );

    cx.simulate_resize(size(px(430.), px(580.)));
    refresh(&mut cx);
    let preview = cx
        .debug_bounds("settings-terminal-preview")
        .context("narrow preview")?;
    let record = cx
        .debug_bounds("settings-record-window.new")
        .context("narrow shortcut row")?;
    assert!(
        preview.bottom() <= record.top(),
        "the preview and form stack in a narrow window"
    );

    Ok(())
}

#[gpui::test]
fn record_a_position_then_restore_the_original_shortcut(cx: &mut TestAppContext) {
    exercise_position(cx).expect("position recording");
}

fn exercise_position(app: &mut TestAppContext) -> Result<()> {
    use gpui::NativeKeyCode::Mac;
    use kade_config::commands::Builtin;

    app.update(scene::prepare);
    let dir = tempfile::tempdir()?;
    let directory = dir.path().to_owned();
    fs::write(
        directory.join("config.lua"),
        r#"return { shortcuts = { bindings = { ["ctrl+n"] = "window.new" } } }"#,
    )?;
    let root = app.open_window(size(px(880.), px(676.)), |window, cx| {
        SettingsView::new(
            directory,
            Err(anyhow::anyhow!("Test registration unavailable.")),
            window,
            cx,
        )
    });
    let mut cx = VisualTestContext::from_window(root.into(), app);
    refresh(&mut cx);
    click(&mut cx, "settings-search")?;
    cx.simulate_keystrokes("w i n d o w . n e w");
    refresh(&mut cx);
    click(&mut cx, "settings-record-position")?;
    click(&mut cx, "settings-record-window.new")?;
    click(&mut cx, "settings-search")?;
    app.update(|cx| {
        let view = root.read(cx).expect("the settings window stays open");
        assert!(
            view.recording.is_none(),
            "the recorder must stop when search has focus"
        );
    });
    click(&mut cx, "settings-record-window.new")?;
    cx.simulate_keystrokes("ctrl-q");
    refresh(&mut cx);
    app.update(|cx| {
        let view = root.read(cx).expect("the settings window stays open");
        assert_eq!(
            view.recording,
            Some(Builtin::NewTab),
            "a missing position must allow another attempt"
        );
        assert!(
            matches!(&view.notice, Some(super::Notice::Error(text)) if text.contains("No position")),
            "tell the user why the recorder cannot use this event"
        );
        assert!(!view.dirty(), "a missing position cannot change the draft");
    });
    cx.simulate_keystrokes("escape");
    refresh(&mut cx);
    click(&mut cx, "settings-record-window.new")?;

    #[cfg(target_os = "macos")]
    {
        use crate::actions::shortcuts::Shortcuts;
        use crate::platform::macos;

        app.update(|cx| {
            macos::set_menus(cx, &Shortcuts::default());
            cx.on_action(|_: &macos::Quit, _| panic!("the recorder must not run Quit"));
        });
        refresh(&mut cx);
        record_key(&mut cx, "cmd-q", Mac(0x0c), Modifiers::command())?;
        app.update(|cx| {
            let view = root.read(cx).expect("the settings window stays open");
            assert!(
                matches!(&view.notice, Some(super::Notice::Error(text)) if text.contains("Quit Kade")),
                "the recorder must report the reserved window shortcut"
            );
            assert!(!view.dirty(), "reserved keys cannot change the draft");
        });
    }

    record_key(
        &mut cx,
        "ctrl-!",
        Mac(0x12),
        Modifiers {
            shift: true,
            control: true,
            ..Modifiers::default()
        },
    )?;
    click(&mut cx, "settings-save")?;
    check_saved_position(dir.path())?;

    click(&mut cx, "settings-reset-window.new")?;
    click(&mut cx, "settings-save")?;
    let (_, shortcuts) = Input::read(dir.path())?.parse()?;
    assert_eq!(
        shortcuts.hint("window.new"),
        "ctrl+n",
        "reset restores the Lua shortcut"
    );
    Ok(())
}

fn check_saved_position(directory: &Path) -> Result<()> {
    use crate::actions::Command;
    use crate::actions::shortcuts::KeyMatch;
    use kade_config::commands::Builtin;
    use kade_config::key;

    let (_, mut shortcuts) = Input::read(directory)?.parse()?;
    assert_eq!(
        shortcuts.hint("window.new"),
        "ctrl+shift+physical:2",
        "save the position and original modifiers"
    );
    let held = key::Modifiers::CONTROL | key::Modifiers::SHIFT;
    assert!(
        matches!(
            shortcuts.key_with_physical(
                "&",
                key::Modifiers::CONTROL,
                key::PhysicalKey::from_evdev(2, held),
                false
            ),
            KeyMatch::Run(Command::Action(Builtin::NewTab))
        ),
        "the saved shortcut must work under another layout"
    );
    Ok(())
}

fn record_key(
    cx: &mut VisualTestContext,
    name: &'static str,
    code: gpui::NativeKeyCode,
    modifiers: Modifiers,
) -> Result<()> {
    use gpui::{KeyDownEvent, Keystroke, PhysicalKey, PlatformInput};
    let event = KeyDownEvent {
        keystroke: Keystroke::parse(name)?,
        physical_key: Some(PhysicalKey { code, modifiers }),
        is_held: false,
        prefer_character_input: false,
    };
    cx.update(|window, cx| window.dispatch_event(PlatformInput::KeyDown(event), cx));
    refresh(cx);
    Ok(())
}

fn click(cx: &mut VisualTestContext, selector: &'static str) -> Result<()> {
    let bounds = cx
        .debug_bounds(selector)
        .with_context(|| format!("Missing control {selector}"))?;
    cx.simulate_click(bounds.center(), Modifiers::default());
    refresh(cx);
    Ok(())
}
