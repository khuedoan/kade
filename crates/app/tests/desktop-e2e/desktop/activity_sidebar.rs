use super::Rig;
use crate::fixture;
use anyhow::{Context as _, Result, ensure};
const TABS_PER_SESSION: usize = 64;

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_activity_identifies_matching_programs() -> Result<()> {
    let mut rig = Rig::try_new()?;
    let _services = rig.enable_accessibility()?;
    let (_app, window) = rig.open(&["--local"])?;

    let report = |name| -> Result<_> {
        let pid = rig.shell_pid(name)?;
        rig.palette("Rename pane")?;
        rig.cmd(name)?;
        rig.cmd(r"printf '\033]7501;state=blocked:app=Deploy:kind=question:msg=UmVhZHk/\007'")?;
        Ok(pid)
    };

    let east = report("East")?;
    rig.palette("Split right")?;
    let west = report("West")?;
    ensure!(east != west);

    rig.palette("Toggle Activity sidebar")?;
    rig.accessible(&["West · Deploy", "selected"])?;
    rig.accessible(&["East · Deploy", "press"])?;
    rig.accessible(&["East · Deploy", "selected"])?;
    rig.expect_shell(east, "East receives input")?;
    rig.screenshot(Some(window), "activity-sidebar-labels.png")?;

    rig.palette("Rename pane")?;
    rig.display.keys(&["ctrl+a"])?;
    rig.cmd("West")?;
    rig.accessible(&["1 · West · Deploy", "selected"])?;
    rig.accessible(&["2 · West · Deploy", "press"])?;
    rig.accessible(&["2 · West · Deploy", "selected"])?;
    rig.expect_shell(
        west,
        "the second pane receives input even with identical names",
    )?;

    rig.palette("Toggle Activity sidebar")?;

    for (number, pid) in [(1, east), (2, west)] {
        rig.display.keys(&["alt+a"])?;
        rig.accessible(&["Find activity…"])?;
        rig.filter_picker(window, "Deploy")?;
        rig.accessible(&["1 · West · Deploy"])?;
        rig.accessible(&["2 · West · Deploy"])?;
        rig.screenshot(Some(window), "activity-search-labels.png")?;

        rig.display.type_text(&format!(" {number}"), 4)?;
        rig.display.keys(&["Return"])?;
        rig.expect_shell(pid, "the search result selects the named pane")?;
    }

    Ok(())
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_activity_opens_another_session_at_capacity() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let directory = rig.session_dir();
    let (_app, window) = rig.open(&[
        "--host-dir",
        directory.to_str().context("Invalid host path")?,
        "--local",
    ])?;
    rig.shell_pid("initial tab")?;
    rig.display.keys(&["alt+t"; TABS_PER_SESSION - 2])?;
    rig.wait_for_tabs(TABS_PER_SESSION - 1)?;

    let remote = rig.shell_pid("a tab that is already open")?;
    rig.cmd(r"printf '\033]7501;state=working:app=Build\007'")?;
    rig.palette("Next host")?;
    let local = rig.shell_pid("the local shell")?;
    ensure!(remote != local);

    rig.cli(&["session", "new", "Release"])?;
    let tab = rig.session_tab("Release")?;
    rig.cli(&[
        "send",
        "--submit",
        &tab.layout.blocks[0].to_string(),
        r"printf '\033]7501;state=blocked:app=Deploy:msg=UmVhZHk/\007'",
    ])?;

    rig.palette("Toggle Activity sidebar")?;
    rig.accessible(&["Show tab sidebar"])?;
    rig.accessible(&["Deploy", "press"])?;
    rig.accessible(&["Deploy", "selected"])?;
    rig.wait_for_tabs(TABS_PER_SESSION)?;
    let deploy = rig.tab_shell(&tab)?;
    ensure!(deploy.pid != local && deploy.pid != remote);
    rig.screenshot(Some(window), "activity-sidebar-full.png")?;

    rig.accessible(&["Build", "press"])?;
    rig.accessible(&["Build", "selected"])?;
    rig.expect_shell(remote, "an existing tab can still receive input")
}

#[test]
#[ignore = "requires the Linux desktop test shell and a private Wayland compositor"]
fn desktop_activity_keeps_focus_for_a_detached_job_at_capacity() -> Result<()> {
    let mut rig = Rig::with_host()?;
    let _services = rig.enable_accessibility()?;
    let directory = rig.session_dir();
    let (_app, window) = rig.open(&[
        "--host-dir",
        directory.to_str().context("Invalid host path")?,
        "--local",
    ])?;
    rig.shell_pid("initial terminal")?;

    rig.display.keys(&["alt+t"; TABS_PER_SESSION - 1])?;
    let mut hosted = rig.host_tabs()?.len();
    while hosted < TABS_PER_SESSION {
        hosted = fixture::wait(
            &format!("the host opens a tab after tab {hosted}"),
            fixture::WAIT,
            || {
                let count = rig.host_tabs()?.len();
                Ok((count > hosted).then_some(count))
            },
        )?;
    }
    ensure!(hosted == TABS_PER_SESSION, "The host has {hosted} tabs");
    rig.wait_for_tabs(TABS_PER_SESSION)?;

    rig.cmd(r"printf '\033]7501;state=blocked:app=Other\007'")?;
    rig.palette("Next host")?;
    let local = rig.shell_pid("local before requesting the job")?;

    rig.cli(&[
        "run",
        "--",
        "/bin/sh",
        "-c",
        r"printf '\033]7501;state=working:app=Approval\007'; IFS= read -r line",
    ])?;

    rig.display.keys(&["alt+a"])?;
    rig.accessible(&["Find activity…"])?;
    rig.accessible(&["Other"])?;
    rig.filter_picker(window, "Approval")?;
    rig.accessible(&["Approval"])?;

    for _ in 0..2 {
        rig.display.keys(&["Return"])?;
        rig.accessible(&["The terminal is detached."])?;
        rig.accessible(&["Approval"])?;
    }

    rig.screenshot(Some(window), "activity-search-full.png")?;

    rig.display.type_text("Other", 4)?;
    rig.accessible(&["No matching activity"])?;
    rig.display.keys(&["Escape"])?;
    rig.expect_shell(local, "the job cannot take input through a different pane")?;
    ensure!(rig.host_tabs()?.len() == TABS_PER_SESSION);

    Ok(())
}
