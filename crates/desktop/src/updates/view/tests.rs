use super::workflow::DAILY;
use super::{Panel, Phase, Preferences, Service, register, show};
use crate::scene::{self, Builtin};
use crate::updates::Channel;
use crate::updates::installation::tests::Fixture;
use crate::updates::installation::{ChannelRelease, Delivery};
use crate::window::APP_ID;
use anyhow::{Context as _, Result};
use gpui::{AnyWindowHandle, Modifiers, TestAppContext, VisualTestContext, px, size};
use std::fs;
use std::time::Duration;

fn refresh(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.update(|window, cx| window.draw(cx).clear(cx));
}

fn click(cx: &mut VisualTestContext, id: &'static str) -> Result<()> {
    let button = cx
        .debug_bounds(id)
        .with_context(|| format!("Missing button {id}"))?;
    cx.simulate_click(button.center(), Modifiers::default());
    refresh(cx);
    Ok(())
}

fn update_window(cx: &TestAppContext) -> Result<VisualTestContext> {
    cx.run_until_parked();
    let handle = cx
        .update(|cx| match cx.global::<Service>().0.read(cx).panel {
            Panel::Open(handle) => Some(handle),
            Panel::Closed | Panel::Opening => None,
        })
        .context("Open update window")?;
    let mut view = VisualTestContext::from_window(handle.into(), cx);
    refresh(&mut view);
    Ok(view)
}

#[gpui::test]
fn update_action_installs_and_rolls_back_only_after_confirmation(cx: &mut TestAppContext) {
    exercise_switch(cx).expect("update and rollback through the desktop");
}

fn exercise_switch(cx: &mut TestAppContext) -> Result<()> {
    let fixture = Fixture::bundle()?;
    let preferences = fixture.root.join("preferences");
    cx.update(|cx| {
        scene::prepare(cx);
        register(
            Ok(preferences.clone()),
            Ok(Delivery::Installed(fixture.installation.clone())),
            cx,
        );
    });
    let workspace = cx.open_window(size(px(1000.), px(720.)), scene::new);
    cx.update(|cx| {
        workspace.update(cx, |deck, window, cx| {
            deck.driver(cx)
                .command(Builtin::CheckForUpdates, window, cx);
        })
    })?;
    let mut view = update_window(cx)?;
    assert!(
        !preferences.exists(),
        "manual check makes no preference changes"
    );
    fixture.selected("build-a")?;

    click(&mut view, "preview")?;
    assert_eq!(
        Preferences::read(&preferences)?.channel,
        Channel::Preview,
        "channel choice persists"
    );
    click(&mut view, "install-update")?;
    assert!(
        cx.pending_prompt()
            .context("install confirmation")?
            .1
            .contains("build-b"),
        "installation names the target release"
    );
    fixture.selected("build-a")?;
    cx.simulate_prompt_answer("Cancel");
    refresh(&mut view);
    fixture.selected("build-a")?;

    click(&mut view, "install-update")?;
    fixture.set_channel(Channel::Preview, &fixture.original)?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert_notice(cx, "The installation or channel changed");
    fixture.selected("build-a")?;

    fixture.set_channel(Channel::Preview, &fixture.next)?;
    click(&mut view, "check-updates")?;
    click(&mut view, "install-update")?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert_notice(cx, "Selected build-b");
    fixture.selected("build-b")?;

    click(&mut view, "rollback-update")?;
    let previous_cli = fixture.original.join("Kade.app/Contents/Helpers/kade");
    let spare = fixture.root.join("fixture-cli");
    fs::rename(&previous_cli, &spare)?;
    cx.simulate_prompt_answer("Restore previous release");
    refresh(&mut view);
    assert_notice(cx, "Invalid previous release");
    fixture.selected("build-b")?;

    fs::rename(&spare, &previous_cli)?;
    click(&mut view, "check-updates")?;
    click(&mut view, "rollback-update")?;
    assert!(
        cx.pending_prompt()
            .context("rollback confirmation")?
            .1
            .contains("build-a"),
        "rollback names the previous release"
    );
    cx.simulate_prompt_answer("Restore previous release");
    refresh(&mut view);
    assert_notice(cx, "Selected build-a");
    fixture.selected("build-a")
}

fn assert_notice(cx: &TestAppContext, expected: &str) {
    cx.update(|cx| {
        let updates = cx.global::<Service>().0.read(cx);
        assert!(
            updates
                .notice
                .as_ref()
                .is_some_and(|notice| notice.contains(expected)),
            "Expected {expected:?}, got {:?}",
            updates.notice,
        );
    });
}

#[gpui::test]
fn periodic_checks_require_opt_in_and_stop_after_opt_out(cx: &TestAppContext) {
    exercise_periodic(cx).expect("periodic checks with the GPUI clock");
}

fn exercise_periodic(cx: &TestAppContext) -> Result<()> {
    let fixture = Fixture::bundle()?;
    let preferences = fixture.root.join("preferences");
    cx.update(|cx| {
        cx.set_app_identity(APP_ID, "Kade");
        register(
            Ok(preferences.clone()),
            Ok(Delivery::Installed(fixture.installation.clone())),
            cx,
        );
    });
    cx.executor().advance_clock(DAILY);
    cx.run_until_parked();
    cx.update(|cx| {
        let updates = cx.global::<Service>().0.read(cx);
        assert!(
            matches!(updates.phase, Phase::Idle),
            "default performs no scheduled check"
        );
    });

    cx.update(show);
    let mut view = update_window(cx)?;
    click(&mut view, "daily-updates")?;
    assert!(Preferences::read(&preferences)?.daily, "opt-in persists");
    fixture.set_channel(Channel::Stable, &fixture.next)?;
    cx.executor()
        .advance_clock(DAILY.saturating_sub(Duration::from_secs(1)));
    refresh(&mut view);
    assert!(
        view.debug_bounds("install-update").is_none(),
        "wait for the full interval"
    );
    cx.executor().advance_clock(Duration::from_secs(1));
    refresh(&mut view);
    assert!(
        view.debug_bounds("install-update").is_some(),
        "deadline reveals the release"
    );
    assert_eq!(
        cx.shown_system_notifications().len(),
        1,
        "scheduled check notifies"
    );
    cx.executor().advance_clock(DAILY);
    refresh(&mut view);
    assert_eq!(
        cx.shown_system_notifications().len(),
        1,
        "the same release gives one notification"
    );
    fixture.selected("build-a")?;

    click(&mut view, "daily-updates")?;
    assert!(!Preferences::read(&preferences)?.daily, "opt-out persists");
    fixture.set_channel(Channel::Stable, &fixture.original)?;
    cx.executor().advance_clock(DAILY);
    refresh(&mut view);
    cx.update(|cx| {
        let updates = cx.global::<Service>().0.read(cx);
        assert!(
            matches!(&updates.phase, Phase::Checked(check) if matches!(check.channel, Ok(ChannelRelease::Available(_)))),
            "opt-out stops subsequent scheduled reads"
        );
    });
    fixture.selected("build-a")
}

#[gpui::test]
fn unpackaged_installation_shows_help_without_checking(cx: &TestAppContext) {
    exercise_unpacked_install(cx).expect("unpackaged installation update help");
}

fn exercise_unpacked_install(cx: &TestAppContext) -> Result<()> {
    let directory = tempfile::tempdir()?;
    let preferences = directory.path().join("preferences");
    let saved = Preferences {
        daily: true,
        ..Preferences::default()
    };
    saved.save(&preferences)?;
    cx.update(|cx| {
        register(Ok(preferences.clone()), Ok(Delivery::External), cx);
        show(cx);
    });
    let mut view = update_window(cx)?;
    assert!(view.debug_bounds("installation-guide").is_some());
    click(&mut view, "check-updates")?;
    click(&mut view, "daily-updates")?;
    cx.executor().advance_clock(DAILY);
    refresh(&mut view);

    cx.update(|cx| {
        let updates = cx.global::<Service>().0.read(cx);
        assert!(matches!(updates.phase, Phase::Idle));
    });
    assert_eq!(Preferences::read(&preferences)?, saved);
    assert_eq!(
        cx.shown_system_notifications(),
        [] as [gpui::SystemNotification; 0]
    );
    Ok(())
}

#[cfg(target_os = "macos")]
#[gpui::test]
fn macos_update_menu_opens_one_window(cx: &mut TestAppContext) {
    exercise_macos_menu(cx).expect("macOS update menu action");
}

#[cfg(target_os = "macos")]
fn exercise_macos_menu(cx: &mut TestAppContext) -> Result<()> {
    use crate::actions::shortcuts::Shortcuts;
    use crate::platform::macos;
    use gpui::OwnedMenuItem;

    let fixture = Fixture::bundle()?;
    cx.update(|cx| {
        scene::prepare(cx);
        macos::set_menus(cx, &Shortcuts::default());
        register(
            Ok(fixture.root.join("preferences")),
            Ok(Delivery::Installed(fixture.installation.clone())),
            cx,
        );
    });
    let workspace = cx.open_window(size(px(1000.), px(720.)), scene::new);
    cx.update(|cx| {
        workspace.update(cx, |_, window, cx| {
            window.activate_window();
            let menu_action = cx
                .get_menus()
                .context("native menus")?
                .into_iter()
                .flat_map(|menu| menu.items)
                .find_map(|item| match item {
                    OwnedMenuItem::Action { name, action, .. } if name == "Check for Updates…" => {
                        Some(action)
                    }
                    _ => None,
                })
                .context("update menu item")?;
            window.dispatch_action(menu_action, cx);
            Ok::<_, anyhow::Error>(())
        })
    })??;
    let mut view = update_window(cx)?;
    assert!(
        view.debug_bounds("desktop-updates").is_some(),
        "native menu opens the update window"
    );
    cx.update(show);
    cx.run_until_parked();
    assert_eq!(
        cx.windows().len(),
        2,
        "opening again focuses the same window"
    );
    fixture.selected("build-a")
}

#[gpui::test]
fn saved_opt_in_checks_on_startup_without_opening_a_window(cx: &TestAppContext) {
    exercise_startup(cx).expect("check the local channel at startup");
}

fn exercise_startup(cx: &TestAppContext) -> Result<()> {
    let fixture = Fixture::bundle()?;
    let directory = fixture.root.join("preferences");
    Preferences {
        channel: Channel::Preview,
        daily: true,
    }
    .save(&directory)?;
    cx.update(|cx| {
        cx.set_app_identity(APP_ID, "Kade");
        register(
            Ok(directory),
            Ok(Delivery::Installed(fixture.installation.clone())),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.shown_system_notifications().len(),
        1,
        "saved opt-in reports the release at startup"
    );
    assert_eq!(
        cx.windows(),
        [] as [AnyWindowHandle; 0],
        "scheduled checks stay in the background"
    );
    fixture.selected("build-a")
}

mod personal;

#[cfg(target_os = "macos")]
mod mac;

mod prebuilt;
