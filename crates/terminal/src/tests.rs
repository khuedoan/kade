use crate::input::{encode_commit, encode_key};
use crate::{
    CellSize, Emulator, Engine, EngineEvent, GridSize, ScrollbackAmount, ScrollbackEdge, Underline,
    UnderlineStyle, Update, screen, theme,
};
use anyhow::Result;
use ghostty_vt::snapshot;
use ghostty_vt::terminal::Terminal;
use kade_config::key::{Modifiers, input as named_key};
use kade_config::theme::DARK_ANSI;
use kade_protocol::terminal;
use kade_protocol::terminal::{
    Decoder, Event as TerminalEvent, Geometry, KeyAction, ProgramStatus, SnapshotMarker,
    TerminalNotice,
};

pub(super) fn attach(host: &Terminal) -> Result<Emulator> {
    let mut attached = Emulator::try_new()?;
    restore(&mut attached, host)?;
    Ok(attached)
}

pub(super) fn restore(attached: &mut Emulator, host: &Terminal) -> Result<()> {
    let snapshot = snapshot::encode(host)?;
    let records = terminal::snapshot_spans(&snapshot).expect("valid snapshot");
    let mut decoder = Decoder::default();
    let mut start = 0;

    for (end, op) in records {
        for chunk in snapshot[start..end].chunks(17) {
            assert!(decoder.receive(b'k', chunk.to_vec())?.is_none());
        }

        attached.apply(decoder.receive(op, vec![])?.expect("snapshot record"))?;
        attached.screen()?;
        start = end;
    }

    assert_eq!(start, snapshot.len());
    Ok(())
}

fn first_screen(host: &Terminal) -> Result<Vec<u8>> {
    let snapshot = snapshot::encode(host)?;
    let records = terminal::snapshot_spans(&snapshot).expect("valid snapshot");
    let (end, op) = records[0];
    assert_eq!(op, b'r');
    Ok(snapshot[..end].to_vec())
}

#[test]
fn grid_resize_preserves_axes_and_distinguishes_pixel_only_changes() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    let grid = GridSize {
        columns: 132,
        rows: 43,
    };

    assert_eq!(terminal.resize(grid)?, Some(grid));
    assert_eq!(terminal.dimensions(), grid);
    assert_eq!(terminal.resize(grid)?, None);

    let cell = CellSize::new(8, 17).expect("nonzero cell size");
    assert_eq!(terminal.resize_with_cells(grid, cell)?, Some(grid));
    assert_eq!(terminal.dimensions(), grid);
    assert_eq!(terminal.screen()?.cell_pixels, cell);
    assert_eq!(terminal.term.get().width_px()?, 132 * 8);
    assert_eq!(terminal.term.get().height_px()?, 43 * 17);
    assert_eq!(terminal.resize_with_cells(grid, cell)?, None);

    Ok(())
}

#[test]
fn repeated_grid_measurements_are_compared_after_clamping() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    let measurement = GridSize {
        columns: 0,
        rows: u16::MAX,
    };
    let applied = GridSize {
        columns: 1,
        rows: 300,
    };

    assert_eq!(terminal.resize(measurement)?, Some(applied));
    assert_eq!(terminal.dimensions(), applied);
    assert_eq!(
        terminal.resize(GridSize {
            columns: 1,
            rows: 301
        })?,
        None
    );

    Ok(())
}

#[test]
fn in_band_resize_returns_the_reply_with_the_size_event() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.feed(b"\x1b[?2048h");

    let Update::Paint(output) = terminal.apply(TerminalEvent::Resized(
        GridSize {
            columns: 120,
            rows: 40,
        }
        .try_into()
        .unwrap(),
    ))?
    else {
        panic!("expected a repaint");
    };

    assert_eq!(output, b"\x1b[48;40;120;760;1080t");
    assert_eq!(
        terminal.feed(b"next"),
        b"",
        "the resize was already reported"
    );

    Ok(())
}
