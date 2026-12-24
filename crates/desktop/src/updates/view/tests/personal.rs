use super::{assert_notice, click, refresh, update_window};
use crate::updates::Channel;
use crate::updates::installation::tests::{NEW_REVISION, PersonalFixture};
use crate::updates::installation::{ChannelRelease, Delivery};
use crate::updates::view::{Phase, Preferences, Service, register, show};
use anyhow::{Context as _, Result};
use gpui::{TestAppContext, VisualTestContext};
use std::fs;
use std::path::Path;

fn open(fixture: &PersonalFixture, cx: &TestAppContext) -> Result<VisualTestContext> {
    cx.update(|cx| {
        register(
            Ok(fixture.pair.root.join("preferences")),
            Ok(Delivery::Installed(fixture.pair.installation.clone())),
            cx,
        );
    });
    cx.update(show);
    update_window(cx)
}

#[gpui::test]
fn personal_update_builds_only_after_approval_and_rolls_back_offline(cx: &TestAppContext) {
    exercise_personal_update(cx).expect("install and restore a personal update");
}

fn exercise_personal_update(cx: &TestAppContext) -> Result<()> {
    let fixture = PersonalFixture::try_new()?;
    let mut view = open(&fixture, cx)?;
    assert_eq!(
        fixture.commands()?,
        "",
        "opening personal updates uses local files"
    );
    click(&mut view, "preview")?;
    assert_eq!(
        Preferences::read(&fixture.pair.root.join("preferences"))?.channel,
        Channel::Preview,
        "the selected channel persists"
    );
    assert_eq!(
        fixture.commands()?,
        "",
        "changing the channel uses local files"
    );

    click(&mut view, "check-updates")?;
    assert!(
        !fixture.pair.next.exists(),
        "a check must leave the output unrealized"
    );
    click(&mut view, "install-update")?;
    let (_, details) = cx
        .pending_prompt()
        .context("personal update confirmation")?;
    assert!(
        details.contains("https://example.invalid/kade.git?ref=next"),
        "{details}"
    );
    assert!(details.contains(NEW_REVISION), "{details}");
    assert!(
        details.contains(fixture.pair.next.to_str().context("fixture output")?),
        "{details}"
    );
    cx.simulate_prompt_answer("Cancel");
    refresh(&mut view);
    assert!(
        !fixture.pair.next.exists(),
        "cancel must leave the output unrealized"
    );

    click(&mut view, "install-update")?;
    fixture.pair.selected("build-a")?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert_notice(cx, &NEW_REVISION[..12]);
    fixture.pair.selected("build-b")?;

    fixture.fail_checks()?;
    let commands = fixture.commands()?;
    click(&mut view, "rollback-update")?;
    cx.simulate_prompt_answer("Restore previous release");
    refresh(&mut view);
    fixture.pair.selected("build-a")?;
    assert_eq!(
        fixture.commands()?,
        commands,
        "rollback runs no Nix commands"
    );
    Ok(())
}

#[gpui::test]
fn failed_and_stale_personal_checks_leave_the_current_pair(cx: &TestAppContext) {
    exercise_stale_check(cx).expect("reject stale and failed personal update checks");
}

fn exercise_stale_check(cx: &TestAppContext) -> Result<()> {
    let fixture = PersonalFixture::try_new()?;
    let mut view = open(&fixture, cx)?;
    click(&mut view, "snapshot")?;
    click(&mut view, "check-updates")?;
    cx.update(|cx| {
        let updates = cx.global::<Service>().0.read(cx);
        assert!(
            matches!(&updates.phase, Phase::Checked(check) if matches!(check.channel, Ok(ChannelRelease::Older))),
            "personal channels distinguish older revisions"
        );
    });
    assert!(
        view.debug_bounds("install-update").is_none(),
        "an older release has no install action"
    );

    click(&mut view, "preview")?;
    click(&mut view, "check-updates")?;
    click(&mut view, "install-update")?;
    fixture.move_channel()?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert_notice(cx, "The installation or channel changed");
    assert!(
        !fixture.pair.next.exists(),
        "stale approval must not start a build"
    );

    fixture.use_cached_result()?;
    click(&mut view, "check-updates")?;
    assert_channel_error(cx, "Nix could not confirm a fresh channel result");
    assert!(
        view.debug_bounds("install-update").is_none(),
        "a cached result has no install action"
    );

    fixture.fail_checks()?;
    click(&mut view, "check-updates")?;
    assert_channel_error(cx, "Fixture repository is offline");
    assert!(
        view.debug_bounds("install-update").is_none(),
        "a failed check has no install action"
    );
    fixture.pair.selected("build-a")
}

fn assert_channel_error(cx: &TestAppContext, expected: &str) {
    cx.update(|cx| {
        let updates = cx.global::<Service>().0.read(cx);
        let Phase::Checked(check) = &updates.phase else {
            panic!("expected the check result");
        };
        let Err(error) = &check.channel else {
            panic!("expected a failed channel check");
        };
        assert!(format!("{error:#}").contains(expected), "{error:#}");
    });
}

#[gpui::test]
fn personal_build_error_keeps_generation_and_reports_failure(cx: &TestAppContext) {
    exercise_build_failure(cx).expect("reject a failed personal build");
}

fn exercise_build_failure(cx: &TestAppContext) -> Result<()> {
    let fixture = PersonalFixture::try_new()?;
    let mut view = open(&fixture, cx)?;
    click(&mut view, "preview")?;
    click(&mut view, "check-updates")?;
    click(&mut view, "install-update")?;
    fixture.fail_builds()?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert_notice(cx, "Fixture build failed");
    fixture.pair.selected("build-a")?;
    assert_eq!(
        fs::read_dir(fixture.pair.root.join("generations"))?.count(),
        1,
        "a failed build leaves only the current generation"
    );
    Ok(())
}

#[gpui::test]
fn packaged_updates_start_only_with_consent_and_reopen_the_selected_pair(cx: &TestAppContext) {
    exercise_package(cx).expect("enable project updates and roll back");
}

fn exercise_package(cx: &TestAppContext) -> Result<()> {
    let fixture = PersonalFixture::try_new()?;
    let package = fixture.package()?;
    let state = fixture.pair.root.join("updates");
    let delivery = package.clone().delivery()?;
    cx.update(|cx| register(Ok(fixture.pair.root.join("preferences")), Ok(delivery), cx));
    cx.update(show);
    let mut view = update_window(cx)?;
    assert!(package.selected()?.is_none());
    click(&mut view, "preview")?;
    click(&mut view, "enable-updates")?;
    let (_, details) = cx.pending_prompt().context("setup confirmation")?;
    assert!(details.contains("https://github.com/khuedoan/kade.git"));
    assert!(details.contains(state.to_str().unwrap()));
    cx.simulate_prompt_answer("Cancel");
    refresh(&mut view);
    assert!(!state.exists());
    assert_eq!(fixture.commands()?, "");

    click(&mut view, "enable-updates")?;
    cx.simulate_prompt_answer("Enable updates");
    refresh(&mut view);
    assert!(package.selected()?.is_none());
    assert!(matches!(
        fixture.package()?.delivery()?,
        Delivery::Installed(_)
    ));
    assert!(!fixture.pair.next.exists());
    click(&mut view, "install-update")?;
    let (_, details) = cx.pending_prompt().context("install confirmation")?;
    assert!(details.contains("github.com/khuedoan/kade.git?ref=dev"));
    assert!(details.contains(NEW_REVISION));
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert_notice(cx, &NEW_REVISION[..12]);
    let selected = fixture
        .package()?
        .selected()?
        .context("start selected desktop")?;
    assert_eq!(
        selected.get_program(),
        fixture.pair.next.join("bin/kade-desktop")
    );
    let root = selected
        .get_envs()
        .find(|(key, _)| *key == "KADE_UPDATE_INSTALLATION")
        .and_then(|(_, value)| value)
        .context("keep the selected installation across exec")?;
    let cli = Path::new(root).join("current/release/bin/kade");
    click(&mut view, "copy-cli-path")?;
    let copied = cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
    assert_eq!(copied.as_deref(), cli.to_str());
    assert_eq!(fs::read_to_string(&cli)?, "cli build-b");
    fixture.pair.selected("build-a")?;

    fixture.fail_checks()?;
    let before = fixture.commands()?;
    click(&mut view, "rollback-update")?;
    cx.simulate_prompt_answer("Restore previous release");
    refresh(&mut view);
    assert_eq!(fs::read_to_string(&cli)?, "cli build-a");
    assert!(fixture.package()?.selected()?.is_none());
    assert_eq!(fixture.commands()?, before);
    Ok(())
}
