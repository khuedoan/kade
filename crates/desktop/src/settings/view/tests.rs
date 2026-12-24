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

#[gpui::test]
fn settings_import_preview_cancel_save_and_reuse_use_native_controls(cx: &mut TestAppContext) {
    exercise_theme_import(cx).expect("settings theme import controls work");
}

fn exercise_theme_import(app: &mut TestAppContext) -> Result<()> {
    app.update(scene::prepare);
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("Blue hour");
    fs::write(&path, "background = #193865\npalette = 15=#99ccff")?;
    let directory = dir.path().to_owned();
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

    click(&mut cx, "settings-theme-mode-system")?;
    click(&mut cx, "settings-scheme-Light")?;
    reject_and_cancel_file_selection(app, &mut cx, dir.path())?;

    click(&mut cx, "settings-import-theme")?;
    app.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    refresh(&mut cx);
    let shown = root.update(app, |view, _, _| view.preview_appearance().0)?;
    let clean = Input::read(dir.path())?.parse()?.0.theme;
    assert_eq!(
        shown.scheme(Appearance::Light).terminal.background,
        0x19_38_65,
        "preview the imported background in the light palette"
    );
    assert_eq!(
        shown.scheme(Appearance::Light).terminal.palette[&15],
        0x99_cc_ff,
        "preview the imported ANSI color"
    );
    assert_eq!(
        shown.scheme(Appearance::Dark).terminal,
        clean.scheme(Appearance::Dark).terminal,
        "keep the dark palette during light preview"
    );
    assert!(
        !dir.path().join("desktop-settings.json").exists(),
        "preview does not write settings"
    );

    cx.simulate_resize(size(px(430.), px(480.)));
    refresh(&mut cx);
    let preview = cx
        .debug_bounds("settings-terminal-preview")
        .context("narrow theme preview")?;
    let cancel = cx
        .debug_bounds("settings-cancel-theme")
        .context("narrow theme cancel")?;
    let save = cx
        .debug_bounds("settings-save")
        .context("narrow theme save")?;
    assert!(
        preview.bottom() < save.top() && cancel.right() <= save.left(),
        "both controls fit below the narrow preview"
    );

    click(&mut cx, "settings-cancel-theme")?;
    let shown = root.update(app, |view, _, _| view.preview_appearance().0)?;
    assert_eq!(
        shown.scheme(Appearance::Light).terminal,
        clean.scheme(Appearance::Light).terminal,
        "cancel restores the prior palette"
    );
    assert_eq!(
        shown.selection(),
        ThemeMode::System,
        "cancel preserves the prior draft edit"
    );
    assert!(
        !dir.path().join("desktop-settings.json").exists(),
        "cancel does not write settings"
    );
    cx.simulate_resize(size(px(880.), px(676.)));
    refresh(&mut cx);

    click(&mut cx, "settings-import-theme")?;
    app.simulate_path_prompt_response(|_| Some(vec![path.clone()]));
    refresh(&mut cx);
    click(&mut cx, "settings-save")?;
    fs::remove_file(path)?;
    let (saved, _) = Input::read(dir.path())?.parse()?;
    assert_eq!(
        saved.theme.scheme(Appearance::Light).terminal.background,
        0x19_38_65,
        "Save applies the theme to the light palette"
    );
    assert_eq!(
        saved.theme.scheme(Appearance::Dark).terminal,
        clean.scheme(Appearance::Dark).terminal,
        "Save preserves the dark palette when light is selected"
    );

    assert_eq!(
        saved.theme.selection(),
        ThemeMode::System,
        "Save applies the prior edit too"
    );
    reuse_saved_theme(app, dir.path(), &clean)
}

fn reject_and_cancel_file_selection(
    app: &TestAppContext,
    cx: &mut VisualTestContext,
    directory: &Path,
) -> Result<()> {
    click(cx, "settings-import-theme")?;
    app.simulate_path_prompt_response(|options| {
        assert!(
            options.files && !options.directories && !options.multiple,
            "pick one theme file"
        );
        None
    });
    refresh(cx);
    assert!(
        cx.debug_bounds("settings-cancel-theme").is_none(),
        "cancel returns to Appearance"
    );

    let broken = directory.join("Broken");
    fs::write(&broken, "background = blue")?;
    click(cx, "settings-import-theme")?;
    app.simulate_path_prompt_response(|_| Some(vec![broken]));
    refresh(cx);
    assert!(
        cx.debug_bounds("settings-status").is_some(),
        "show the import error in Settings"
    );
    assert!(
        cx.debug_bounds("settings-cancel-theme").is_none(),
        "a broken file cannot enter preview"
    );

    Ok(())
}

fn reuse_saved_theme(app: &mut TestAppContext, directory: &Path, clean: &Theme) -> Result<()> {
    let directory = directory.to_owned();
    let config = directory.clone();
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
    click(&mut cx, "settings-scheme-Dark")?;
    click(&mut cx, "settings-saved-theme-Blue hour")?;
    cx.simulate_keystrokes("escape");
    refresh(&mut cx);
    assert!(
        cx.debug_bounds("settings-cancel-theme").is_none(),
        "Escape cancels reuse"
    );
    assert_eq!(
        Input::read(&config)?
            .parse()?
            .0
            .theme
            .scheme(Appearance::Dark)
            .terminal,
        clean.scheme(Appearance::Dark).terminal,
        "Escape preserves the stored dark palette"
    );

    click(&mut cx, "settings-saved-theme-Blue hour")?;
    click(&mut cx, "settings-save")?;
    let (saved, _) = Input::read(&config)?.parse()?;
    assert_eq!(
        saved.theme.scheme(Appearance::Dark).terminal.background,
        0x19_38_65,
        "the stored theme applies without the source file"
    );
    assert_eq!(
        saved.theme.scheme(Appearance::Light).terminal.background,
        0x19_38_65,
        "reuse leaves the previously saved light palette in place"
    );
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

#[gpui::test]
fn settings_cursor_previews_then_saves_discards_and_resets(cx: &mut TestAppContext) {
    exercise_cursor(cx).expect("cursor settings work through the settings window");
}

fn exercise_cursor(app: &mut TestAppContext) -> Result<()> {
    use kade_config::theme::{CursorEffect, CursorEffectMotion};

    app.update(scene::prepare);
    let dir = tempfile::tempdir()?;
    fs::write(
        dir.path().join("config.lua"),
        r#"return {terminal = {cursor_effect = "off", cursor_effect_motion = "animated"}}"#,
    )?;
    let directory = dir.path().to_owned();
    let root = app.open_window(size(px(880.), px(676.)), |window, cx| {
        SettingsView::new(
            directory,
            Err(anyhow::anyhow!("Test registration unavailable.")),
            window,
            cx,
        )
    });
    let clock = app.executor();
    let mut cx = VisualTestContext::from_window(root.into(), app);
    refresh(&mut cx);
    click(&mut cx, "settings-search")?;
    cx.simulate_keystrokes("c u r s o r space e f f e c t");
    refresh(&mut cx);
    let before = preview_quads(&mut cx)?;
    click(&mut cx, "settings-cursor-effect-trail")?;
    clock.advance_clock(Duration::from_millis(360));
    refresh(&mut cx);
    assert!(
        preview_quads(&mut cx)? > before,
        "animation paints a trailing cursor"
    );
    click(&mut cx, "settings-cursor-motion-static")?;
    assert_eq!(
        preview_quads(&mut cx)?,
        before,
        "static motion removes the trail"
    );
    click(&mut cx, "settings-cursor-effect-gradient")?;
    click(&mut cx, "settings-cursor-motion-static")?;
    assert!(
        preview_quads(&mut cx)? > before,
        "the unsaved gradient paints in the terminal preview"
    );
    assert!(
        !dir.path().join("desktop-settings.json").exists(),
        "cursor choices stay in the draft"
    );

    click(&mut cx, "settings-reload")?;
    assert_eq!(
        preview_quads(&mut cx)?,
        before,
        "discard removes the preview gradient"
    );
    assert!(
        cx.debug_bounds("settings-reset-cursor").is_none(),
        "discard clears the cursor overrides"
    );
    click(&mut cx, "settings-cursor-effect-gradient")?;
    click(&mut cx, "settings-cursor-motion-static")?;
    click(&mut cx, "settings-save")?;
    let saved = Input::read(dir.path())?.parse()?.0.terminal;
    assert_eq!(
        saved.cursor_effect,
        CursorEffect::Gradient,
        "save applies the selected effect"
    );
    assert_eq!(
        saved.cursor_effect_motion,
        CursorEffectMotion::Static,
        "save applies the selected motion"
    );

    click(&mut cx, "settings-reset-cursor")?;
    click(&mut cx, "settings-save")?;
    let reset = Input::read(dir.path())?.parse()?.0.terminal;
    assert_eq!(
        reset.cursor_effect,
        CursorEffect::Off,
        "reset restores the Lua effect"
    );
    assert_eq!(
        reset.cursor_effect_motion,
        CursorEffectMotion::Animated,
        "reset restores the Lua motion"
    );
    assert_eq!(
        preview_quads(&mut cx)?,
        before,
        "the reset cursor paints without a decoration"
    );
    Ok(())
}

fn preview_quads(cx: &mut VisualTestContext) -> Result<usize> {
    let bounds = cx
        .debug_bounds("settings-terminal-preview")
        .context("terminal preview")?;
    Ok(cx.update(|window, _| {
        let clip = bounds.scale(window.scale_factor());
        window
            .painted_quads()
            .iter()
            .filter(|quad| clip.contains(&quad.bounds.center()))
            .count()
    }))
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn option_side_settings_save_and_restore_the_lua_choice(app: &mut TestAppContext) {
    exercise_option_side_settings(app)
        .expect("Option settings save the selected side and can restore Lua");
}

#[cfg(target_os = "macos")]
fn exercise_option_side_settings(app: &mut TestAppContext) -> Result<()> {
    use kade_config::key::option::OptionKeyBehavior;

    app.update(scene::prepare);
    let dir = tempfile::tempdir()?;
    fs::write(
        dir.path().join("config.lua"),
        r#"return {terminal = {option_key = "left_alt"}}"#,
    )?;
    let directory = dir.path().to_owned();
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
    cx.simulate_keystrokes("o p t i o n");
    refresh(&mut cx);
    click(&mut cx, "settings-option-right-alt")?;
    click(&mut cx, "settings-save")?;
    assert_eq!(
        Input::read(dir.path())?.parse()?.0.terminal.option_key,
        OptionKeyBehavior::RightAlt,
        "the saved setting selects the right Option key"
    );
    let saved: serde_json::Value = serde_json::from_str(&fs::read_to_string(
        dir.path().join("desktop-settings.json"),
    )?)?;
    assert_eq!(
        saved["option_key"], "right_alt",
        "the setting uses the Lua spelling"
    );

    click(&mut cx, "settings-option-reset")?;
    click(&mut cx, "settings-save")?;
    assert_eq!(
        Input::read(dir.path())?.parse()?.0.terminal.option_key,
        OptionKeyBehavior::LeftAlt,
        "reset restores the left Option key from Lua"
    );
    Ok(())
}

#[gpui::test]
fn settings_launch_at_login_is_independent_and_reports_native_failure(cx: &mut TestAppContext) {
    exercise_launch_at_login(cx)
        .expect("launch-at-login settings work through the settings window");
}

fn exercise_launch_at_login(app: &mut TestAppContext) -> Result<()> {
    use crate::platform::login::{Preference, Registration, Status};
    use std::cell::Cell;
    use std::rc::Rc;

    struct Fake {
        status: Cell<Status>,
        reject: Cell<bool>,
    }

    impl Registration for Rc<Fake> {
        fn status(&self) -> Result<Status> {
            Ok(self.status.get())
        }

        fn set(&self, preference: Preference) -> Result<Status> {
            anyhow::ensure!(!self.reject.get(), "Startup settings are locked.");
            let status = match preference {
                Preference::Enabled => Status::Enabled,
                Preference::Disabled => Status::Disabled,
            };
            self.status.set(status);
            Ok(status)
        }
    }

    app.update(scene::prepare);
    let dir = tempfile::tempdir()?;
    let directory = dir.path().to_owned();
    let fake = Rc::new(Fake {
        status: Cell::new(Status::Disabled),
        reject: Cell::new(false),
    });
    let registration = Rc::clone(&fake);
    let root = app.open_window(size(px(880.), px(676.)), |window, cx| {
        SettingsView::new(directory, Ok(Box::new(registration)), window, cx)
    });
    let mut cx = VisualTestContext::from_window(root.into(), app);
    refresh(&mut cx);

    click(&mut cx, "settings-theme-mode-dark")?;
    click(&mut cx, "settings-search")?;
    cx.simulate_keystrokes("l a u n c h space a t space l o g i n");
    refresh(&mut cx);
    click(&mut cx, "settings-launch-at-login")?;
    assert_eq!(
        fake.status()?,
        Status::Enabled,
        "the first click enables native registration"
    );
    assert!(
        !dir.path().join("desktop-settings.json").exists(),
        "a login change does not save the draft"
    );

    click(&mut cx, "settings-reload")?;
    assert_eq!(
        fake.status()?,
        Status::Enabled,
        "discard leaves native registration enabled"
    );
    assert!(
        !dir.path().join("desktop-settings.json").exists(),
        "discard does not create desktop settings"
    );

    fake.reject.set(true);
    click(&mut cx, "settings-launch-at-login")?;
    assert_eq!(
        fake.status()?,
        Status::Enabled,
        "a rejected change keeps registration enabled"
    );
    assert!(
        cx.debug_bounds("settings-launch-at-login-error").is_some(),
        "the native failure is visible"
    );

    fake.reject.set(false);
    click(&mut cx, "settings-launch-at-login")?;
    assert_eq!(
        fake.status()?,
        Status::Disabled,
        "retry unregisters the desktop"
    );
    assert!(
        cx.debug_bounds("settings-launch-at-login-error").is_none(),
        "a successful change clears the previous error"
    );
    Ok(())
}

#[gpui::test]
fn close_confirmation_setting_can_override_and_restore_lua(app: &mut TestAppContext) {
    use kade_config::CloseConfirmation::{Always, Never};

    app.update(scene::prepare);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.lua");
    let source = "return {workspace={close_confirmation='never'}}";
    fs::write(&path, source).unwrap();
    let directory = dir.path().to_owned();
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

    cx.simulate_keystrokes("c l o s i n g");
    refresh(&mut cx);
    click(&mut cx, "settings-close-always").unwrap();
    let current = || {
        Input::read(dir.path())
            .unwrap()
            .parse()
            .unwrap()
            .0
            .workspace
            .close_confirmation
    };
    assert_eq!(current(), Never);
    click(&mut cx, "settings-save").unwrap();
    assert_eq!(current(), Always);

    click(&mut cx, "settings-close-reset").unwrap();
    click(&mut cx, "settings-save").unwrap();
    assert_eq!(current(), Never);
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}

#[gpui::test]
fn settings_composition_stays_in_the_focused_field(app: &mut TestAppContext) {
    use super::Field;
    use crate::components::query_field::probe::input;

    app.update(scene::prepare);
    let dir = tempfile::tempdir().unwrap();
    let source = "return {terminal = {font_family = 'Lua font'}}";
    fs::write(dir.path().join("config.lua"), source).unwrap();
    let directory = dir.path().to_owned();
    let root = app.open_window(size(px(880.), px(676.)), |window, cx| {
        SettingsView::new(
            directory,
            Err(anyhow::anyhow!("Test registration unavailable.")),
            window,
            cx,
        )
    });
    let mut cx = VisualTestContext::from_window(root.into(), app);
    cx.update(|window, _| window.activate_window());
    refresh(&mut cx);

    let mut search = input(&mut cx);
    cx.update(|window, cx| {
        search.replace_and_mark_text_in_range(None, "候補", None, window, cx);
    });
    refresh(&mut cx);
    click(&mut cx, "settings-color-hex").unwrap();
    cx.simulate_keystrokes("secondary-a");
    let mut color = input(&mut cx);
    cx.update(|window, cx| {
        assert!(!search.accepts_text_input(window, cx));
        search.replace_text_in_range(None, "late", window, cx);
        color.replace_and_mark_text_in_range(None, "#00", None, window, cx);
    });
    let dirty = || app.update(|cx| root.read(cx).unwrap().dirty());
    assert!(!dirty());
    refresh(&mut cx);
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| {
        assert_eq!(color.marked_text_range(window, cx), None);
        assert_eq!(
            color.selected_text_range(false, window, cx).unwrap().range,
            0..7
        );
        color.replace_text_in_range(None, "#123456", window, cx);
    });
    assert!(dirty());
    cx.simulate_keystrokes("secondary-z");
    assert!(!dirty(), "Undo left a color override");
    cx.simulate_keystrokes("secondary-shift-z");
    assert!(dirty());

    cx.simulate_keystrokes("ctrl-f");
    refresh(&mut cx);
    let mut new_search = input(&mut cx);
    cx.update(|window, cx| {
        assert!(!search.accepts_text_input(window, cx));
        assert_eq!(new_search.text_length_utf16(window, cx), Some(0));
        new_search.replace_text_in_range(None, "font", window, cx);
    });
    refresh(&mut cx);
    click(&mut cx, "settings-font-family").unwrap();
    cx.simulate_keystrokes("secondary-a");
    let mut family = input(&mut cx);
    cx.update(|window, cx| {
        family.replace_and_mark_text_in_range(None, "ひら", None, window, cx);
        family.replace_and_mark_text_in_range(None, "ヒラギノ", None, window, cx);
    });
    app.update(|cx| {
        let view = root.read(cx).unwrap();
        assert!(view.draft.as_ref().unwrap().edits.font_family.is_none());
    });
    cx.update(|window, cx| {
        family.replace_text_in_range(None, "ヒラギノ 角ゴ", window, cx);
    });
    cx.simulate_keystrokes("secondary-z");
    app.update(|cx| {
        let view = root.read(cx).unwrap();
        assert_eq!(view.query(Field::Family).as_str(), "Lua font");
        assert!(view.draft.as_ref().unwrap().edits.font_family.is_none());
        assert_eq!(view.query(Field::Color).as_str(), "#123456");
    });
    cx.simulate_keystrokes("secondary-shift-z");
    app.update(|cx| {
        let view = root.read(cx).unwrap();
        assert_eq!(view.query(Field::Color).as_str(), "#123456");
        assert_eq!(view.query(Field::Search).as_str(), "font");
        assert_eq!(
            view.draft.as_ref().unwrap().edits.font_family.as_deref(),
            Some("ヒラギノ 角ゴ")
        );
    });
    cx.simulate_keystrokes("ctrl-s");
    refresh(&mut cx);
    let (config, _) = Input::read(dir.path()).unwrap().parse().unwrap();
    assert_eq!(
        config.terminal.font_family.as_deref(),
        Some("ヒラギノ 角ゴ")
    );
}
