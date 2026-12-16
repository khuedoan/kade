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

#[test]
fn composition_commit_uses_associated_text_only_when_requested() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    let commit = "漢e\u{301}";
    assert_eq!(
        encode_commit(terminal.term.get(), commit)?,
        commit.as_bytes()
    );

    terminal.feed(b"\x1b[>11u");
    assert_eq!(
        encode_commit(terminal.term.get(), commit)?,
        commit.as_bytes()
    );

    terminal.feed(b"\x1b[>31u");
    assert_eq!(
        encode_commit(terminal.term.get(), commit)?,
        b"\x1b[0;1;28450:101:769u"
    );
    assert_eq!(encode_commit(terminal.term.get(), "")?, b"");

    Ok(())
}

#[test]
fn control_chords_follow_the_programs_keyboard_mode() -> Result<()> {
    let mut terminal = crate::new_terminal(GridSize::INITIAL)?;
    for (chord, plain, kitty, xterm) in [
        ("ctrl+shift+2", "\0", "\x1b[50;6u", "\x1b[27;6;64~"),
        ("ctrl+i", "\t", "\x1b[105;5u", "\x1b[27;5;105~"),
        ("ctrl+m", "\r", "\x1b[109;5u", "\x1b[27;5;109~"),
        ("ctrl+[", "\x1b", "\x1b[91;5u", "\x1b[27;5;91~"),
        ("ctrl+shift+a", "", "\x1b[97;6u", "\x1b[27;6;65~"),
        ("ctrl+shift+m", "", "\x1b[109;6u", "\x1b[27;6;77~"),
        ("ctrl+;", "", "\x1b[59;5u", "\x1b[27;5;59~"),
        ("ctrl+.", "", "\x1b[46;5u", "\x1b[27;5;46~"),
    ] {
        let key = named_key(chord, KeyAction::Press)?;
        terminal.vt_write(b"\x1b[>1u");
        assert_eq!(encode_key(&terminal, &key)?, kitty.as_bytes(), "{chord}");
        terminal.vt_write(b"\x1b[<u\x1b[>4;2m");
        assert_eq!(encode_key(&terminal, &key)?, xterm.as_bytes(), "{chord}");
        terminal.vt_write(b"\x1b[>4;0m");
        for action in [KeyAction::Press, KeyAction::Repeat] {
            let event = named_key(chord, action)?;
            assert_eq!(encode_key(&terminal, &event)?, plain.as_bytes(), "{chord}");
        }
        let release = named_key(chord, KeyAction::Release)?;
        assert_eq!(encode_key(&terminal, &release)?, b"", "{chord}");
    }
    Ok(())
}

#[test]
fn plain_control_chords_use_the_layout_text() -> Result<()> {
    let terminal = crate::new_terminal(GridSize::INITIAL)?;
    for action in [KeyAction::Press, KeyAction::Repeat] {
        let mut event = named_key("ctrl+shift+2", action)?;
        event.consumed_modifiers = Modifiers::SHIFT.bits();
        assert_eq!(encode_key(&terminal, &event)?, b"\0");

        event.text = Some("\"".into());
        assert_eq!(encode_key(&terminal, &event)?, b"");

        event.text = Some("e\u{301}".into());
        assert_eq!(encode_key(&terminal, &event)?, "e\u{301}".as_bytes());
    }
    Ok(())
}

#[test]
fn media_keys_follow_kitty_keyboard_modes() -> Result<()> {
    let mut terminal = crate::new_terminal(GridSize::INITIAL)?;
    let play = named_key("media_play_pause", KeyAction::Press)?;
    let next = named_key("ctrl+media_next", KeyAction::Repeat)?;
    let release = named_key("media_play_pause", KeyAction::Release)?;
    assert_eq!(encode_key(&terminal, &play)?, b"");

    terminal.vt_write(b"\x1b[>3u");
    assert_eq!(encode_key(&terminal, &play)?, b"\x1b[57430u");
    assert_eq!(encode_key(&terminal, &next)?, b"\x1b[57435;5:2u");
    assert_eq!(encode_key(&terminal, &release)?, b"\x1b[57430;1:3u");

    Ok(())
}

#[test]
fn lean_scroll_traces() -> Result<()> {
    let traces = include_str!("../tests/fixtures/scroll.tsv");
    assert_eq!(traces.lines().count(), 24);

    for line in traces.lines() {
        let mut fields = line.split('\t');
        let rows: u16 = fields.next().unwrap().parse()?;
        let last: u64 = fields.next().unwrap().parse()?;
        let steps = fields.next().unwrap();

        let mut terminal = Emulator::try_new()?;
        terminal.resize(GridSize { columns: 16, rows })?;
        let lines = usize::from(rows) + usize::try_from(last)? - 1;
        terminal.feed(&b"line\r\n".repeat(lines));
        assert_eq!(terminal.scroll_position()?, (last, last));

        let mut offset = last;
        for step in steps.chars() {
            let next: u64 = fields.next().unwrap().parse()?;
            let changed = match step {
                't' => terminal.scroll_to_edge(ScrollbackEdge::Top),
                'b' => terminal.scroll_to_edge(ScrollbackEdge::Bottom),
                'U' => terminal.scroll_by(ScrollbackAmount::PageFraction(-0.5)),
                'D' => terminal.scroll_by(ScrollbackAmount::PageFraction(0.5)),
                'u' => terminal.scroll_by(ScrollbackAmount::Lines(-1)),
                'd' => terminal.scroll_by(ScrollbackAmount::Lines(1)),
                '-' => terminal.scroll_by(ScrollbackAmount::Lines(-2)),
                '+' => terminal.scroll_by(ScrollbackAmount::Lines(100)),
                _ => panic!("Unknown command {step}"),
            };

            assert_eq!(changed, next != offset, "{line}, step {step}");
            assert_eq!(
                terminal.scroll_position()?,
                (next, last),
                "{line}, step {step}"
            );

            let start = u32::try_from(next)?;
            let end: u32 = fields.next().unwrap().parse()?;
            assert_eq!(terminal.visible_rows()?, start..start + u32::from(rows));
            assert_eq!(terminal.scroll_pixels(7., 14.), next < last);
            assert_eq!(terminal.visible_rows()?, start..end, "{line}, step {step}");
            assert_eq!(terminal.align_scroll(), next < last);
            offset = next;
        }

        for _ in 0..6 {
            let target: u64 = fields.next().unwrap().parse()?;
            let top: u64 = fields.next().unwrap().parse()?;
            let cursor = terminal.reveal_copy_row(target, offset);
            assert!(cursor < rows, "{line}, target {target}");
            assert_eq!(top + u64::from(cursor), target, "{line}");
            assert_eq!(terminal.scroll_position()?, (top, last), "{line}");
            offset = top;
        }

        assert!(fields.next().is_none());
    }

    Ok(())
}

#[test]
fn grid_text_keeps_blank_lines_and_whole_graphemes_at_the_right_edge() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 8,
        rows: 5,
    })?;
    terminal.feed("\x1b[2;2H界\x1b[2;8Hx\u{301}\x1b[4;1Hend".as_bytes());

    assert_eq!(terminal.screen()?.grid_text(), "\n 界    x\u{301}\n\nend");
    Ok(())
}
