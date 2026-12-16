use crate::theme::{self, TerminalColors};
use crate::{Emulator, GridSize, Screen};
use anyhow::Result;
use kade_protocol::terminal::Event;
use std::sync::Arc;

fn colors() -> TerminalColors {
    TerminalColors {
        force_palette_for_text: true,
        foreground: 0xca_ca_ca,
        background: 0x17_17_17,
        selection_foreground: 0x12_34_56,
        selection_background: 0xab_cd_ef,
        palette: [(1, 0xfa_05_08), (4, 0x01_02_ee), (201, 0x05_ea_02)].into(),
        ..TerminalColors::default()
    }
}

fn ink(frame: &Screen, at: u16) -> (u32, u32) {
    let span = frame
        .spans()
        .find(|span| (span.x..span.x + span.cells).contains(&at))
        .expect("visible cell");
    (span.fg, span.bg)
}

#[test]
fn truecolor_indexed_and_custom_entries_follow_live_reload() -> Result<()> {
    let mut custom = colors();
    let original = TerminalColors {
        force_palette_for_text: false,
        ..custom.clone()
    };
    let mut terminal = Emulator::with_colors(original.clone())?;
    terminal.feed(b"a\x1b[38;2;253;0;0mb\x1b[38;5;21mc\x1b[38;5;201md");
    let before = terminal.screen()?;
    assert_eq!(ink(&before, 1).0, 0xfd_00_00);
    assert_eq!(ink(&before, 2).0, 0x00_00_ff);

    terminal.set_colors(&custom)?;
    let after = terminal.screen()?;
    assert_eq!(ink(&after, 0).0, custom.foreground);
    assert_eq!(ink(&after, 1).0, custom.palette[&1]);
    assert_eq!(ink(&after, 2).0, custom.palette[&4]);
    assert_eq!(ink(&after, 3).0, custom.palette[&201]);
    assert_eq!(before.grid_text(), after.grid_text());
    assert!(Arc::ptr_eq(&after, &terminal.screen()?));

    custom.palette.insert(1, 0xee_10_10);
    terminal.set_colors(&custom)?;
    let updated = terminal.screen()?;
    assert_eq!(ink(&updated, 1).0, custom.palette[&1]);

    terminal.set_colors(&original)?;
    assert_eq!(terminal.screen()?, before);
    Ok(())
}

#[test]
fn a_program_palette_change_recolors_existing_text_and_its_underline() -> Result<()> {
    let mut term = Emulator::with_colors(TerminalColors {
        auto_contrast: false,
        ..Default::default()
    })?;
    term.feed(b"\x1b[34;4;58:5:4mblue");
    let before = term.screen()?;
    term.feed(b"\x1b]4;4;rgb:12/34/56\x07");
    let after = term.screen()?;

    let run = after.spans().next().unwrap();
    assert_eq!(run.text, "blue");
    assert_ne!(run.fg, before.spans().next().unwrap().fg);
    assert_eq!(run.fg, 0x12_34_56);
    assert_eq!(
        run.decoration.unwrap().underline.unwrap().color,
        Some(run.fg)
    );
    Ok(())
}

#[test]
fn only_the_displayed_ink_changes_and_selection_takes_priority() -> Result<()> {
    let custom = colors();
    let mut terminal = Emulator::with_colors(custom.clone())?;
    terminal.feed(b"\x1b[38;2;253;0;0;48;2;1;2;230mA\x1b[7mB\x1b[2mC\x1b[8mD");
    let frame = terminal.screen()?;
    assert_eq!(ink(&frame, 0), (custom.palette[&1], 0x01_02_e6));
    assert_eq!(ink(&frame, 1), (custom.palette[&4], 0xfd_00_00));
    assert_eq!(
        ink(&frame, 2),
        (theme::faint(custom.palette[&4], 0xfd_00_00), 0xfd_00_00)
    );
    assert_eq!(frame.grid_text(), "ABC");

    terminal.start_selection(1, 0, false)?;
    terminal.extend_selection(2, 0)?;
    let selected = terminal.screen()?;
    assert_eq!(ink(&selected, 0), ink(&frame, 0));
    assert_eq!(
        ink(&selected, 1),
        (custom.selection_foreground, custom.selection_background)
    );
    terminal.clear_selection()?;
    assert_eq!(terminal.screen()?, frame);
    Ok(())
}

#[test]
fn contrast_uses_the_mapped_color_but_never_reveals_concealed_text() -> Result<()> {
    let mut custom = colors();
    custom.auto_contrast = true;
    custom.palette.insert(3, 0x20_20_20);

    let mut terminal = Emulator::with_colors(custom.clone())?;
    terminal.feed(b"\x1b[38;2;33;33;33mA\x1b[38;2;23;23;23mB\x1b[8mC");
    let screen = terminal.screen()?;
    assert_eq!(
        ink(&screen, 0).0,
        theme::readable(0x20_20_20, custom.background)
    );
    let (fg, bg) = ink(&screen, 1);
    assert_eq!(fg, bg);
    assert_eq!(screen.grid_text(), "AB");
    Ok(())
}

#[test]
fn a_block_cursor_preserves_its_fill_when_it_matches_the_cell_background() -> Result<()> {
    let mut theme = colors();
    theme.cursor = 0x11_22_33;
    let mut terminal = Emulator::with_colors(theme.clone())?;
    terminal.feed(b"\x1b[48;2;17;34;51;38;2;177;13;23mtext\r\x1b[2 q");
    let forced = terminal.screen()?;

    theme.force_palette_for_text = false;
    terminal.set_colors(&theme)?;
    let original = terminal.screen()?;
    assert_ne!(ink(&forced, 0).0, ink(&original, 0).0);
    assert_eq!(forced.cursor_colors(), original.cursor_colors());
    assert_eq!(forced.cursor_color, original.cursor_color);
    assert_eq!(forced.cursor, original.cursor);
    Ok(())
}

#[test]
fn image_pixels_and_placement_survive_theme_changes() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.feed(b"\x1b_Ga=T,f=32,i=1,s=1,v=1,c=1,r=1;/wAA/w==\x1b\\");
    let raw = terminal.screen()?;
    let red = Some((1, 1, vec![0, 0, 255, 255]));
    assert_eq!(terminal.image_bgra(raw.images[0].key), red);

    terminal.set_colors(&colors())?;
    let mapped = terminal.screen()?;
    assert_eq!(mapped.images, raw.images);
    assert_eq!(terminal.image_bgra(mapped.images[0].key), red);
    Ok(())
}

#[test]
fn scrollback_snapshot_and_replay_apply_the_readers_palette() -> Result<()> {
    let custom = colors();
    let mut host = Emulator::try_new()?;
    let grid = GridSize {
        columns: 16,
        rows: 3,
    };
    let stream = b"\x1b[38;2;253;0;0mfirst\r\nsecond\r\nthird\r\nfourth";
    host.resize(grid)?;
    host.feed(stream);

    let mut client = Emulator::with_colors(custom.clone())?;
    client.resize(grid)?;
    super::restore(&mut client, host.term.get())?;
    client.scroll(-1);
    let history = client.screen()?;
    assert!(history.grid_text().starts_with("first"));
    assert_eq!(ink(&history, 0).0, custom.palette[&1]);

    let original = TerminalColors {
        force_palette_for_text: false,
        ..custom.clone()
    };
    client.set_colors(&original)?;
    let raw = client.screen()?;
    assert_eq!(raw.grid_text(), history.grid_text());
    assert_eq!(ink(&raw, 0).0, 0xfd_00_00);

    client.set_colors(&custom)?;
    client.apply(Event::Reset)?;
    client.apply(Event::Replay(stream.to_vec()))?;
    let replay = client.screen()?;
    assert_eq!(ink(&replay, 0).0, custom.palette[&1]);
    assert_eq!(host.screen()?.spans().next().unwrap().fg, 0xfd_00_00);
    Ok(())
}

#[test]
fn an_edit_shares_unmodified_rows_until_the_next_palette_change() -> Result<()> {
    let mut custom = colors();
    let mut terminal = Emulator::with_colors(custom.clone())?;
    terminal.feed(b"\x1b[38;2;253;0;0mfirst\r\nsecond\r\nthird");
    let initial = terminal.screen()?;

    terminal.feed(b"\x1b[2;1Hchange");
    let changed = terminal.screen()?;
    for ((y, before), (_, after)) in initial
        .paint_rows(false)
        .zip(changed.paint_rows(false))
        .take(3)
    {
        assert_eq!(Arc::ptr_eq(before, after), y != 1);
    }

    custom.palette.insert(1, 0xf0_10_10);
    terminal.set_colors(&custom)?;
    let remapped = terminal.screen()?;
    for ((_, before), (_, after)) in changed
        .paint_rows(false)
        .zip(remapped.paint_rows(false))
        .take(3)
    {
        assert!(!Arc::ptr_eq(before, after));
        assert_eq!(before.spans()[0].fg, 0xfa_05_08);
        assert_eq!(after.spans()[0].fg, 0xf0_10_10);
    }

    Ok(())
}
