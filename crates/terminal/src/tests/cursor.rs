use crate::theme::CursorStyle::{Bar, Block, Underline};
use crate::{Emulator, GridSize};
use anyhow::Result;
use kade_protocol::terminal::{Event as TerminalEvent, SnapshotMarker};

const HOST_GRID: GridSize = GridSize {
    columns: 32,
    rows: 4,
};

#[test]
fn cursor_covers_both_halves_of_a_wide_cell_and_only_one_ascii_cell() -> Result<()> {
    let mut term = Emulator::try_new()?;
    term.feed("\x1b[2 q界ab\r".as_bytes());
    assert_eq!(term.screen()?.cursor_bounds(), Some((0, 2)));
    term.feed(b"\x1b[2G");
    assert_eq!(term.screen()?.cursor_bounds(), Some((0, 2)));

    term.feed(b"\x1b[4G");
    assert_eq!(term.screen()?.cursor_bounds(), Some((3, 1)));
    Ok(())
}

#[test]
fn cursor_stays_visible_over_a_matching_cell_background() -> Result<()> {
    let mut term = Emulator::try_new()?;
    term.feed(b"\x1b]12;#112233\x07\x1b[48;2;17;34;51mX\r\x1b[2 q");
    let screen = term.screen()?;
    let (fill, ink) = screen.cursor_colors();
    assert_eq!(ink, 0x11_22_33);
    assert_ne!(fill, ink);

    term.feed(b"\x1b]11;#112233\x07\x1b[2;1H");
    let (fill, ink) = term.screen()?.cursor_colors();
    assert_ne!(fill, ink);

    term.feed(b"\x1b]12;#808080\x07\x1b[38;2;128;128;128;48;2;128;128;128mX\r\x1b[2 q");
    assert_eq!(term.screen()?.cursor_colors(), (0, 0x80_80_80));

    Ok(())
}

#[test]
fn attaching_to_a_host_preserves_explicit_cursor_modes_and_applies_local_defaults() -> Result<()> {
    for (bytes, expected, blink) in [
        (b"".as_slice(), Bar, false),
        (b"\x1b[3 q".as_slice(), Underline, true),
    ] {
        let mut host = Emulator::try_new()?;
        host.feed(bytes);

        let mut client = Emulator::try_new()?;
        client.set_cursor_defaults(Bar, false)?;
        client.apply_snapshot(
            SnapshotMarker::Screen,
            super::first_screen(host.term.get())?,
        )?;
        let cursor = client.screen()?.cursor.unwrap();
        assert_eq!((cursor.style, cursor.blinking), (expected, blink));

        client.feed(b"\x1b[0 q");
        let reset = client.screen()?.cursor.unwrap();
        assert_eq!((reset.style, reset.blinking), (Bar, false));
    }

    Ok(())
}

#[test]
fn a_program_can_disable_blink_before_the_first_paint() -> Result<()> {
    let mut client = Emulator::try_new()?;
    client.set_cursor_defaults(Bar, true)?;
    let mut host = crate::new_terminal(HOST_GRID)?;

    for bytes in [b"".as_slice(), b"\x1b[2 q"] {
        host.vt_write(bytes);
        client.apply_snapshot(SnapshotMarker::Screen, super::first_screen(&host)?)?;
        client.feed(b"\x1b[0 q\x1b[?12l");
        let cursor = client.screen()?.cursor.unwrap();
        assert_eq!(cursor.style, Bar);
        assert!(!cursor.blinking);
    }

    Ok(())
}

#[test]
fn lean_cursor_restore() -> Result<()> {
    fn check(term: &mut Emulator, expected: &str, case: &str) -> Result<()> {
        let cursor = term.screen()?.cursor.expect("visible cursor");
        let steady = match cursor.style {
            Block => 2,
            Underline => 4,
            Bar => 6,
        };

        assert_eq!(
            steady - u8::from(cursor.blinking),
            expected.parse::<u8>()?,
            "{case}"
        );
        Ok(())
    }

    let cases = include_str!("../../tests/fixtures/cursor.tsv");
    assert_eq!(cases.lines().count(), 294);

    for case in cases.lines() {
        let [pref, primary, alt, active, restored] =
            case.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let style = match pref {
            "1" | "2" => Block,
            "3" | "4" => Underline,
            "5" | "6" => Bar,
            _ => panic!("invalid preference in {case}"),
        };

        let mut host = crate::new_terminal(HOST_GRID)?;
        let mut client = Emulator::try_new()?;
        client.set_cursor_defaults(style, matches!(pref, "1" | "3" | "5"))?;

        host.vt_write(format!("\x1b[{primary} q\x1b[?1049h\x1b[{alt} q").as_bytes());
        client.apply_snapshot(SnapshotMarker::Screen, super::first_screen(&host)?)?;
        check(&mut client, active, case)?;

        client.feed(b"\x1b[?1049l");
        check(&mut client, restored, case)?;

        host.vt_write(b"\x1b[?1049l");
        client.apply_snapshot(SnapshotMarker::Screen, super::first_screen(&host)?)?;
        check(&mut client, restored, case)?;

        client.feed(b"\x1b[0 q");
        check(&mut client, pref, case)?;
    }

    Ok(())
}

#[test]
fn cursor_preference_changes_reach_both_screens_and_respect_program_shapes() -> Result<()> {
    for (primary, expected) in [("", Underline), ("\x1b[2 q", Block), ("\x1b[6 q", Bar)] {
        let mut host = crate::new_terminal(HOST_GRID)?;
        host.vt_write(primary.as_bytes());
        host.vt_write(b"\x1b[?1049h\x1b[0 q");

        let mut client = super::attach(&host)?;
        client.set_cursor_defaults(Bar, false)?;
        assert_eq!(client.screen()?.cursor.unwrap().style, Bar);

        client.set_cursor_defaults(Underline, true)?;
        client.feed(b"\x1b[?1049l");
        let cursor = client.screen()?.cursor.unwrap();
        assert_eq!(cursor.style, expected);
        assert!(cursor.blinking);

        host.vt_write(b"\x1b[?1049l");
        client.apply_snapshot(SnapshotMarker::Screen, super::first_screen(&host)?)?;
        assert_eq!(client.screen()?.cursor.unwrap(), cursor);

        client.feed(b"\x1b[0 q");
        let reset = client.screen()?.cursor.unwrap();
        assert_eq!(reset.style, Underline);
        assert!(reset.blinking);
    }

    Ok(())
}

#[test]
fn program_cursor_changes_update_the_screen_without_moving_the_cursor() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.set_cursor_defaults(Bar, false)?;

    for (code, style, blinking) in [
        (1, Block, true),
        (2, Block, false),
        (3, Underline, true),
        (4, Underline, false),
        (5, Bar, true),
        (6, Bar, false),
        (0, Bar, false),
    ] {
        terminal.feed(b"\x1b[");
        terminal.feed(format!("{code} q").as_bytes());
        let cursor = terminal.screen()?.cursor.expect("cursor in viewport");
        assert_eq!(
            (cursor.style, cursor.blinking),
            (style, blinking),
            "CSI {code} q"
        );
    }

    Ok(())
}

#[test]
fn cursor_defaults_follow_configuration_and_survive_a_reset() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.set_cursor_defaults(Bar, true)?;
    let cursor = terminal.screen()?.cursor.expect("initial cursor");
    assert_eq!(cursor.style, Bar);
    assert!(cursor.blinking);

    terminal.feed(b"\x1b[2 q");
    terminal.set_cursor_defaults(Underline, false)?;
    assert_eq!(terminal.screen()?.cursor.unwrap().style, Block);

    terminal.feed(b"\x1b[0 q");
    assert_eq!(terminal.screen()?.cursor.unwrap().style, Underline);

    terminal.apply(TerminalEvent::Reset)?;
    assert_eq!(terminal.screen()?.cursor.unwrap().style, Underline);

    Ok(())
}

#[test]
fn hidden_cursor_keeps_the_composition_position() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 20,
        rows: 6,
    })?;
    terminal.feed(b"\x1b[4;9H\x1b[?25l");

    let cursor = terminal
        .screen()?
        .cursor
        .expect("cursor is in the viewport");
    assert_eq!((cursor.column, cursor.row), (8, 3));
    assert!(!cursor.visible);

    Ok(())
}

#[test]
fn lean_cursor_reports() -> Result<()> {
    for case in include_str!("../../tests/fixtures/position.tsv").lines() {
        let [rows, cols, row, col, text, y, x]: [&str; 7] =
            case.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let start = format!("\x1b[{row};{col}H");
        let expected = format!("\x1b[{y};{x}R");

        for cut in 0..=text.len() {
            let mut term = Emulator::try_new()?;
            term.resize(GridSize {
                columns: cols.parse()?,
                rows: rows.parse()?,
            })?;
            term.feed(start.as_bytes());

            let (first, rest) = text.as_bytes().split_at(cut);
            term.feed(first);
            term.feed(rest);

            assert_eq!(
                term.feed(b"\x1b[6n"),
                expected.as_bytes(),
                "{case} after byte {cut}"
            );
        }
    }

    Ok(())
}
