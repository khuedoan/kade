use super::{click, refresh, update_window};
use crate::updates::installation::Delivery;
use crate::updates::installation::tests::prebuilt::Fixture;
use crate::updates::view::{register, show};
use anyhow::{Context as _, Result};
use gpui::TestAppContext;
use std::fs;

#[gpui::test]
fn signed_update_checks_and_switches_only_after_approval(cx: &TestAppContext) {
    exercise(cx).expect("approve an update and offline rollback in the desktop");
}

fn exercise(cx: &TestAppContext) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let root = temp.path().canonicalize()?;
    let fixture = Fixture::try_new(root.clone())?;
    let (original, _) = fixture.release("1")?;
    let (_, artifact) = fixture.release("2")?;
    let package = fixture.package(&original)?;
    let Delivery::Installed(installation) = package.clone().delivery()? else {
        anyhow::bail!("The signed package should already support checks");
    };
    let original_cli = fs::read(installation.cli_path())?;
    cx.update(|cx| {
        register(
            Ok(root.join("preferences")),
            Ok(Delivery::Installed(installation.clone())),
            cx,
        );
    });
    cx.update(show);
    let mut view = update_window(cx)?;
    assert!(
        view.debug_bounds("enable-updates").is_none(),
        "a signed package needs no setup"
    );

    click(&mut view, "check-updates")?;
    click(&mut view, "install-update")?;
    let (_, details) = cx.pending_prompt().context("signed release confirmation")?;
    assert!(details.contains("SHA-256"), "{details}");
    assert!(details.contains("release 2"), "{details}");
    cx.simulate_prompt_answer("Cancel");
    refresh(&mut view);
    assert!(
        package.selected()?.is_none(),
        "cancel changed the selection"
    );

    click(&mut view, "install-update")?;
    let bytes = fs::read(&artifact)?;
    fs::write(&artifact, b"changed")?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert!(
        package.selected()?.is_none(),
        "a failed update changed the selection"
    );

    fs::write(&artifact, bytes)?;
    click(&mut view, "check-updates")?;
    click(&mut view, "install-update")?;
    cx.simulate_prompt_answer("Install update");
    refresh(&mut view);
    assert!(
        package.selected()?.is_some(),
        "the confirmed pair must be selected"
    );
    assert_ne!(fs::read(installation.cli_path())?, original_cli);

    fs::rename(root.join("feed"), root.join("offline"))?;
    click(&mut view, "rollback-update")?;
    cx.simulate_prompt_answer("Restore previous release");
    refresh(&mut view);
    assert!(
        package.selected()?.is_none(),
        "rollback did not restore the original desktop"
    );
    assert_eq!(fs::read(installation.cli_path())?, original_cli);
    Ok(())
}
