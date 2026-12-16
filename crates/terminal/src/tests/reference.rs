//! Compare a fragmented attachment with one uninterrupted libghostty terminal.

use crate::{Emulator, GridSize, SCROLLBACK_BYTES, Update};
use anyhow::Result;
use ghostty_vt::fmt::{Format, Formatter, FormatterOptions};
use ghostty_vt::terminal::{Event as VtEvent, Options, Terminal};
use kade_protocol::frame::FRAME_LIMIT;
use kade_protocol::terminal::Event;

const GRID: GridSize = GridSize {
    columns: 32,
    rows: 6,
};

fn reference() -> Result<Terminal> {
    let mut terminal = Terminal::new(Options {
        cols: GRID.columns,
        rows: GRID.rows,
        max_scrollback: SCROLLBACK_BYTES,
    })?;
    terminal.set_continuation_max_bytes(FRAME_LIMIT)?;
    terminal.resize(GRID.columns, GRID.rows, 9, 19)?;

    Ok(terminal)
}

fn output(terminal: &mut Terminal, bytes: &[u8]) -> Vec<u8> {
    terminal.vt_write(bytes);

    let mut replies = Vec::new();
    for event in terminal.events() {
        if let VtEvent::PtyWrite(bytes) = event {
            replies.extend(bytes);
        }
    }

    replies
}

fn contents(terminal: &Terminal) -> Result<Vec<u8>> {
    let options = FormatterOptions::new().with_format(Format::Vt);
    Ok(Formatter::new(terminal, options)?.format_alloc()?.to_vec())
}

fn compare(client: &mut Emulator, expected: &Terminal, at: &str) -> Result<()> {
    let terminal = client.term.get();
    assert_eq!(terminal.active_screen()?, expected.active_screen()?, "{at}");
    assert_eq!(terminal.cursor_x()?, expected.cursor_x()?, "{at}");
    assert_eq!(terminal.cursor_y()?, expected.cursor_y()?, "{at}");
    assert_eq!(
        terminal.is_cursor_visible()?,
        expected.is_cursor_visible()?,
        "{at}"
    );

    assert_eq!(
        terminal.is_mouse_tracking()?,
        expected.is_mouse_tracking()?,
        "{at}"
    );
    assert_eq!(
        terminal.kitty_keyboard_flags()?,
        expected.kitty_keyboard_flags()?,
        "{at}"
    );

    assert_eq!(terminal.title()?, expected.title()?, "{at}");
    assert_eq!(terminal.pwd()?, expected.pwd()?, "{at}");
    assert_eq!(contents(terminal)?, contents(expected)?, "{at}");

    Ok(())
}

#[test]
fn every_snapshot_cut_matches_uninterrupted_ghostty() -> Result<()> {
    use anyhow::Context as _;

    let mut cuts = 0;

    for (case, data) in [
        ("unicode", "a界e\u{301}🇭🇺🙂\r\n\x1b[6n"),
        (
            "style",
            "\x1b[1;4:3;38;2;234;56;7mcolor\x1b[0m plain\x1b[6n",
        ),
        ("alt", "main\x1b[?1049h\x1b[?25l\x1b[2;3Halternate\x1b[6n"),
        (
            "app cursor",
            "\x1b[5 qmain\x1b[?1049h\x1b[2 qapp\x1b[?1049l",
        ),
        ("hidden primary", "main\x1b[?1049h\x1b[2 qapp\x1b[?1049l"),
        (
            "cursor reset",
            "\x1b[6 qmain\x1b[?1049h\x1b[0 qapp\x1b[?1049l",
        ),
        ("block reset", "\x1b[2 qM\x1b[?1049h\x1b[0 qa\x1b[?1049l"),
        ("request style", "\x1bP$q q\x1b\\\x1b[5 q\x1bP$q q\x1b\\"),
        ("cursor blink", "main\x1b[?1049happ\x1b[?1049l\x1b[?12h"),
        ("reset", "old\x1b[?1049hhide\x1bcnew\x1b[6n"),
        ("save", "one\x1b7\x1b[3;5Htwo\x1b8!\x1b[6n"),
        (
            "prompt",
            "\x1b]133;A\x07$ \x1b]133;B\x07cmd\x1b]133;C\x07\r\n\x1b]133;D;0\x07",
        ),
        (
            "scroll region",
            "a\r\nb\r\nc\r\nd\r\ne\x1b[2;4r\x1b[4;1H\nnew\x1b[6n",
        ),
        ("return", "primary\x1b[?1049hhide\x1b[?1049l\x1b[6n"),
        (
            "modes",
            "\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[>3u\x1b[?u\x1b[5n",
        ),
        (
            "title",
            "\x1b]2;Build 界\x07\x1b]7;file:///tmp/notes\x1b\\ok",
        ),
        (
            "link",
            "\x1b]8;;https://example.test/app\x1b\\click\x1b]8;;\x1b\\",
        ),
        ("edit", "abc\r\nxyz\x1b[1;1H\x1b[2P\x1b[3@t\x1b[1K\x1b[6n"),
        (
            "wrap",
            "one two three four five six seven eight\r\n1\r\n2\r\n3\r\n4\r\n5\r\n6\x1b[6n",
        ),
    ] {
        let bytes = data.as_bytes();
        let mut expected = reference()?;
        let replies = output(&mut expected, bytes);

        let mut continuous = Emulator::try_new()?;
        continuous.resize(GRID)?;
        assert_eq!(continuous.feed(bytes), replies, "{case}");
        compare(&mut continuous, &expected, case)?;

        for cut in 0..=bytes.len() {
            let at = format!("{case} at byte {cut}");
            let mut host = crate::new_terminal(GRID)?;
            host.resize(GRID.columns, GRID.rows, 9, 19)?;
            let mut received = output(&mut host, &bytes[..cut]);
            let mut attached = super::attach(&host).with_context(|| at.clone())?;

            for byte in &bytes[cut..] {
                let Update::Paint(event) = attached.apply(Event::Output(vec![*byte]))? else {
                    panic!("expected a terminal update for {at}");
                };

                received.extend(event);
            }

            assert_eq!(received, replies, "{at}");
            compare(&mut attached, &expected, &at)?;
            assert_eq!(attached.screen()?, continuous.screen()?, "{at}");
            cuts += 1;
            assert_eq!(attached.paste("test")?, continuous.paste("test")?, "{at}");
        }
    }

    assert_eq!(cuts, 655);
    Ok(())
}
