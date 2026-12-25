use super::Device;
use anyhow::{Context as _, Result, ensure};
use kade_client::api::{close_id, session_id, window_id};
use kade_protocol::api::window::WindowView;
use kade_protocol::{SessionId, WindowId};
use serde_json::{Value, json};
use std::slice;

fn reserved(client: &Device<'_>, id: WindowId) -> Result<()> {
    let err = client
        .launch(&json!({"kind":"new_window","id":id}))
        .expect_err("reused a reserved window");
    ensure!(
        format!("{err:#}").contains("Tab ID is reserved for Undo"),
        "{err:#}"
    );
    Ok(())
}

fn restore(owner: &Device<'_>, other: &Device<'_>, target: &Value) -> Result<()> {
    let request = json!({"op":"client.undo_close","target":target});
    let err = other
        .api(&request)
        .expect_err("another device restored this close");
    ensure!(
        format!("{err:#}").contains("can no longer be restored"),
        "{err:#}"
    );
    owner.api(&request)?;
    Ok(())
}

fn selection(
    desk: &Device<'_>,
    laptop: &Device<'_>,
    session: SessionId,
    original: &WindowView,
) -> Result<()> {
    let extra = [window_id(), window_id(), window_id()];
    for id in extra {
        desk.launch(&json!({"kind":"new_window","id":id,"session":session}))?;
    }
    let chosen = [extra[2], extra[0]];
    laptop.api(&json!({"op":"window.move","selection":chosen,"before":original.id}))?;
    let moved = desk.windows(session)?;
    let ids = |windows: &[WindowView]| windows.iter().map(|w| w.id).collect::<Vec<_>>();
    ensure!(ids(&moved) == [extra[0], extra[2], original.id, extra[1]]);
    let snapshot = desk.catalog()?;
    let name = super::super::catalog::terminal_name(&snapshot, moved[0].layout.blocks[0])?;
    let pid = desk.record(name, "echo $$", "group-pid")?;
    desk.api(&json!({"op":"window.transfer","selection":chosen,"session":null}))?;
    ensure!(ids(&laptop.windows(session)?) == [original.id, extra[1]]);
    laptop.api(&json!({"op":"window.transfer","selection":chosen,"session":session}))?;
    let grouped = desk.windows(session)?;
    ensure!(ids(&grouped) == ids(&moved));
    let close = close_id();
    desk.api(&json!({"op":"window.close","at":desk.catalog()?.catalog.version,"selection":extra,"close":close}))?;
    ensure!(laptop.windows(session)? == slice::from_ref(original));
    for id in extra {
        reserved(laptop, id)?;
    }
    restore(desk, laptop, &json!({"selection":close}))?;
    ensure!(desk.windows(session)? == grouped);
    ensure!(laptop.record(name, "echo $$", "group-undo-pid")? == pid);
    laptop.api(&json!({"op":"window.close","at":laptop.catalog()?.catalog.version,"selection":extra,"close":close_id()}))?;
    ensure!(desk.windows(session)? == slice::from_ref(original));
    Ok(())
}

pub(super) fn check(
    desk: &Device<'_>,
    laptop: &Device<'_>,
    forge: &Device<'_>,
) -> Result<WindowView> {
    let session = session_id();
    let id = window_id();
    desk.api(&json!({"op":"session.create","id":session,"name":"Release"}))?;
    laptop.launch(&json!({"kind":"new_window","session":session,"id":id}))?;
    desk.api(&json!({"op":"window.rename","id":id,"name":"Deploy"}))?;
    let initial = laptop.windows(session)?;
    let main_id = &initial[0].layout.blocks[0];
    let snapshot = desk.catalog()?;
    let main = snapshot
        .catalog
        .terminal(*main_id)
        .context("missing main terminal")?
        .process(snapshot.catalog.version.epoch);
    laptop.launch(&json!({"kind":"split","id":id,"pane":"logs","anchor":main,"direction":"right","percent":50}))?;
    let logs = desk
        .catalog()?
        .catalog
        .process("logs")
        .context("missing logs process")?;
    desk.api(&json!({"op":"block.rename","terminal":logs,"label":"Logs"}))?;
    laptop.api(&json!({"op":"window.resize","id":id,"resize":{"mode":"divider","first":main,"second":logs,"ratio":0.65}}))?;
    let before = desk.windows(session)?;
    ensure!(before.len() == 1 && laptop.windows(session)? == before);
    ensure!(
        before[0].layout.name == "Deploy"
            && serde_json::to_value(&before[0].layout.tree)?["r"] == 0.65
    );
    ensure!(
        forge
            .catalog()?
            .catalog
            .sessions
            .iter()
            .all(|s| s.id != session)
    );
    let pid = desk.record("logs", "cd /tmp && echo $$", "before-undo")?;
    let partial = close_id();
    laptop
        .api(&json!({"op":"window.close_blocks","at":laptop.catalog()?.catalog.version,"source":id,"terminals":[logs],"close":partial}))?;
    ensure!(desk.windows(session)?[0].layout.blocks == slice::from_ref(main_id));
    let last = close_id();
    desk.api(&json!({"op":"window.close_blocks","at":desk.catalog()?.catalog.version,"source":id,"terminals":[main],"close":last}))?;
    ensure!(laptop.windows(session)?.is_empty());
    reserved(laptop, id)?;
    restore(desk, laptop, &json!({"blocks":last}))?;
    restore(laptop, desk, &json!({"blocks":partial}))?;
    ensure!(laptop.windows(session)? == before);
    laptop.api(&json!({"op":"window.close","at":laptop.catalog()?.catalog.version,"selection":[id],"close":close_id()}))?;
    ensure!(desk.windows(session)?.is_empty());
    reserved(desk, id)?;
    let resolved = laptop.api(&json!({"op":"client.resolve_undo","selector":{"window":id}}))?;
    restore(laptop, desk, &json!({"resolved":resolved["records"][0]}))?;
    ensure!(laptop.windows(session)? == before);
    let close = close_id();
    let at = laptop.catalog()?.catalog.version;
    laptop.api(&json!({"op":"session.close","id":session,"close":close,"at":at}))?;
    ensure!(desk.windows(session)?.is_empty());
    ensure!(
        desk.catalog()?
            .catalog
            .sessions
            .iter()
            .all(|s| s.id != session)
    );
    reserved(desk, id)?;
    restore(
        laptop,
        desk,
        &json!({"session":{"id":session,"close":close,"at":at}}),
    )?;
    ensure!(laptop.windows(session)? == before);
    ensure!(laptop.record("logs", "echo $$", "after-undo")? == pid);
    selection(desk, laptop, session, &before[0])?;

    let block = desk
        .catalog()?
        .catalog
        .process("logs")
        .context("missing logs")?
        .block;
    laptop.api(&json!({"op":"block.zoom","window":id,"block":block}))?;
    let focused = desk.windows(session)?.remove(0);
    ensure!(
        focused.focus.is_active
            && focused.focus.focused_block_id == block
            && focused.focus.zoomed_block_id == Some(block)
    );
    Ok(focused)
}
