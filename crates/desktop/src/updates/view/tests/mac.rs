use super::{assert_notice, click, refresh, update_window};
use crate::updates::Channel;
use crate::updates::installation::tests::mac::MacFixture;
use crate::updates::installation::{ChannelRelease, Delivery};
use crate::updates::view::{Phase, Preferences, Service, register, show};
use crate::window::APP_ID;
use anyhow::{Context as _, Result};
use gpui::TestAppContext;
use std::{fs, slice};

#[gpui::test]
fn mac_channel_builds_the_confirmed_commit_and_restores_the_pair_offline(cx: &TestAppContext) {
    exercise_mac_update(cx).expect("install and restore the Mac bundle");
}

fn exercise_mac_update(cx: &TestAppContext) -> Result<()> {
    let fixture = MacFixture::try_new()?;
    let preferences = fixture.root.join("preferences");
    cx.update(|cx| {
        register(
            Ok(preferences.clone()),
            Ok(Delivery::Installed(fixture.installation.clone())),
            cx,
        );
    });
    cx.run_until_parked();
    assert_eq!(
        cx.shown_system_notifications().len(),
        0,
        "checks start only after opting in"
    );

    cx.update(show);
    let mut view = update_window(cx)?;
    click(&mut view, "preview")?;
    assert_eq!(Preferences::read(&preferences)?.channel, Channel::Preview);
    assert!(view.debug_bounds("install-update").is_none());
    assert_eq!(fixture.builds()?, Vec::<String>::new());

    click(&mut view, "check-updates")?;
    assert_offer(cx)?;
    click(&mut view, "install-update")?;
    let (_, details) = cx.pending_prompt().context("Mac update confirmation")?;
    assert!(details.contains(fixture.repository.as_str()), "{details}");
    assert!(details.contains("refs/tags/next"), "{details}");
    assert!(details.contains(&fixture.next), "{details}");
    assert_eq!(fixture.builds()?, Vec::<String>::new());
    cx.simulate_prompt_answer("Cancel");
    refresh(&mut view);
    fixture.selected("first")?;
    assert_eq!(fixture.builds()?, Vec::<String>::new());

    click(&mut view, "install-update")?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert_notice(cx, &fixture.next[..12]);
    assert_eq!(fixture.builds()?, slice::from_ref(&fixture.next));
    fixture.selected("second")?;

    fixture.go_offline()?;
    fs::remove_file(fixture.root.join("channels.json"))?;
    click(&mut view, "check-updates")?;
    assert!(view.debug_bounds("install-update").is_none());
    click(&mut view, "rollback-update")?;
    cx.simulate_prompt_answer("Restore previous release");
    refresh(&mut view);
    fixture.selected("first")?;
    assert_eq!(fixture.builds()?, slice::from_ref(&fixture.next));
    Ok(())
}

#[gpui::test]
fn mac_channel_rejects_stale_approval_and_keeps_the_pair_on_build_failure(cx: &TestAppContext) {
    exercise_mac_failure(cx).expect("reject stale approval and keep the Mac pair");
}

fn exercise_mac_failure(cx: &TestAppContext) -> Result<()> {
    let fixture = MacFixture::try_new()?;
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
    assert_offer(cx)?;
    assert_eq!(cx.shown_system_notifications().len(), 1);
    assert_eq!(cx.windows().len(), 0, "a background check opened a window");
    assert_eq!(fixture.builds()?, Vec::<String>::new());

    cx.update(show);
    let mut view = update_window(cx)?;
    click(&mut view, "install-update")?;
    fixture.move_tag()?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert_notice(cx, "The installation or channel changed");
    assert_eq!(fixture.builds()?, Vec::<String>::new());
    fixture.selected("first")?;

    click(&mut view, "snapshot")?;
    click(&mut view, "check-updates")?;
    click(&mut view, "install-update")?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert_notice(cx, "Fixture build failed");
    assert_eq!(fixture.builds()?.len(), 1);
    fixture.selected("first")?;
    assert_eq!(fs::read_dir(fixture.root.join("generations"))?.count(), 1);
    Ok(())
}

fn assert_offer(cx: &TestAppContext) -> Result<()> {
    cx.update(|cx| {
        let updates = cx.global::<Service>().0.read(cx);
        match &updates.phase {
            Phase::Checked(check) => match &check.channel {
                Ok(ChannelRelease::Available(_)) => Ok(()),
                Err(error) => anyhow::bail!("Channel check failed. {error:#}"),
                _ => anyhow::bail!("The channel had no update offer"),
            },
            Phase::Failed(error) => anyhow::bail!("{error}"),
            _ => anyhow::bail!("The channel check did not finish"),
        }
    })
}
