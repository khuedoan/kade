//! Check that moving the picker selection never activates a row.

use super::fixture::Split;
use anyhow::{Result, ensure};
use gpui::HeadlessAppContext;
use kade_desktop::scene::Builtin;
use kade_protocol::terminal::ProgramStatus;

pub(super) fn run(cx: &mut HeadlessAppContext) -> Result<()> {
    let mut view = Split::try_new(cx)?;
    let status =
        serde_json::from_str(r#"{"state":"blocked","title":"Review","msg":"Select a target"}"#)?;
    view.cx.update(|cx| view.driver.publish_tabs(cx))?;
    view.cx
        .update(|cx| view.driver.activity(&[(view.right, &status)], cx))?;
    let idle = view.frame("picker-idle")?;
    let start = view.state()?;

    for (action, label) in [
        (Builtin::OpenCommandPalette, "commands"),
        (Builtin::FindPane, "panes"),
        (Builtin::SwitchTab, "tabs"),
        (Builtin::SwitchSession, "sessions"),
        (Builtin::Activity, "activity"),
        (Builtin::FindTerminalText, "find"),
    ] {
        view.command(action)?;
        let open = view.frame(&format!("picker-{label}"))?;
        ensure!(open.image != idle.image, "{label} did not open");

        if action == Builtin::FindPane {
            view.key("up")?;
            let previous = view.frame("picker-panes-previous")?;
            ensure!(
                previous.image != open.image,
                "Up did not select the first pane"
            );
            ensure!(view.state()?.focus == start.focus, "Up activated a pane");
        }

        view.key("down")?;
        let next = view.frame(&format!("picker-{label}-next"))?;
        ensure!(next.image != idle.image, "Down dismissed {label}");

        let moved = view.state()?;
        ensure!(
            moved.tab == start.tab && moved.focus == start.focus,
            "Down activated a result in {label}"
        );

        match action {
            Builtin::OpenCommandPalette | Builtin::SwitchSession => {
                ensure!(next.image != open.image, "Down did not move in {label}");
            }
            Builtin::FindPane => {
                ensure!(
                    next.image == open.image,
                    "Down did not restore the last pane"
                );
            }
            Builtin::FindTerminalText => {
                ensure!(moved.find.as_deref() == Some(""), "Down changed Find");
                ensure!(next.image == open.image, "Down moved the empty Find field");
            }
            Builtin::SwitchTab | Builtin::Activity => {
                ensure!(
                    next.image == open.image,
                    "Down moved past the only {label} row"
                );
            }
            _ => unreachable!("unlisted picker"),
        }

        view.key("escape")?;
        let closed = view.frame(&format!("picker-{label}-closed"))?;
        ensure!(
            closed.image == idle.image,
            "Escape left stale {label} pixels"
        );

        let end = view.state()?;
        ensure!(
            end.tab == start.tab && end.focus == start.focus,
            "{label} changed focus"
        );
    }

    activate_activity(&mut view, &status)?;
    activate_tab(&mut view)
}

fn activate_activity(view: &mut Split<'_>, blocked: &ProgramStatus) -> Result<()> {
    let idle = serde_json::from_str(r#"{"state":"idle","app":"editor","msg":"Ready"}"#)?;
    view.cx.update(|cx| {
        view.driver
            .activity(&[(view.left, &idle), (view.right, blocked)], cx)
    })?;
    view.command(Builtin::Activity)?;
    let open = view.frame("picker-activity-pair")?;

    view.key("down")?;
    let next = view.frame("picker-activity-second")?;
    ensure!(next.image != open.image, "Down skipped the idle activity");
    ensure!(
        view.state()?.focus == Some(view.right),
        "Down switched panes"
    );

    view.key("enter")?;
    drop(view.frame("picker-activity-activated")?);
    ensure!(
        view.state()?.focus == Some(view.left),
        "Enter missed the idle activity"
    );
    Ok(())
}

fn activate_tab(view: &mut Split<'_>) -> Result<()> {
    let first = view.state()?;
    let second = view.new_tab("Second tab")?;
    view.cx.update(|cx| view.driver.publish_tabs(cx))?;
    view.command(Builtin::SwitchTab)?;
    let open = view.frame("picker-tabs-pair")?;

    view.key("up")?;
    let previous = view.frame("picker-tabs-first")?;
    ensure!(previous.image != open.image, "Up skipped the first tab");
    ensure!(view.state()?.focus == Some(second), "Up switched tabs");

    view.key("enter")?;
    drop(view.frame("picker-tabs-activated")?);
    let activated = view.state()?;
    ensure!(
        activated.tab == first.tab && activated.focus == first.focus,
        "Enter did not restore the first tab and its selected pane"
    );
    Ok(())
}
