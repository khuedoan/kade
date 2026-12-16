mod cursor;
mod palette;
mod reference;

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

#[test]
fn replay_updates_the_title_without_answering_queries_twice() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    let query = b"\x1b]2;old title\x07\x1b[5n";
    let Update::Paint(output) = terminal.apply(TerminalEvent::Replay(query.to_vec()))? else {
        panic!("expected a replay update");
    };
    assert_eq!(output, b"");
    assert_eq!(terminal.terminal_title(), Some("old title"));
    assert_eq!(terminal.feed(b"\x1b[5n"), b"\x1b[0n");
    Ok(())
}

#[test]
fn terminfo_query_reports_the_process_entry() -> Result<()> {
    let mut engine = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
    engine.set_terminfo_name("xterm-kade")?;
    let replies = engine
        .feed(b"\x1bP+q544e\x1b\\")
        .filter_map(|event| match event {
            EngineEvent::Reply(bytes) => Some(bytes),
            _ => None,
        })
        .flatten()
        .collect::<Vec<_>>();
    assert_eq!(
        replies.to_ascii_lowercase(),
        b"\x1bp1+r544e=787465726d2d6b616465\x1b\\"
    );
    assert!(engine.set_terminfo_name(&"t".repeat(129)).is_err());
    Ok(())
}

#[test]
fn only_live_program_writes_can_copy_text() -> Result<()> {
    let mut engine = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
    let mut copy = |bytes: &[u8]| {
        engine.feed(bytes).find_map(|event| match event {
            EngineEvent::ClipboardWrite(text) => Some(text),
            _ => None,
        })
    };

    assert_eq!(copy(b"\x1b]52;c;a2"), None);
    assert_eq!(copy(b"FkZQ==\x07").as_deref(), Some("kade"));
    assert_eq!(copy(b"\x1b]52;c;?\x07"), None);
    assert_eq!(copy(b"\x1b]52;c;/w==\x07"), None);
    assert_eq!(copy(b"\x1b]52;c;\x07"), None);
    assert_eq!(copy(b"\x1b]52;p;a2FkZQ==\x07"), None);

    let mut view = Emulator::try_new()?;
    let bytes = b"\x1b]52;c;a2FkZQ==\x07".to_vec();
    for event in [
        TerminalEvent::Replay(bytes.clone()),
        TerminalEvent::Output(bytes),
    ] {
        assert!(matches!(view.apply(event)?, Update::Paint(_)));
    }
    Ok(())
}

#[test]
fn only_the_host_reports_terminal_notices() -> Result<()> {
    let mut engine = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
    let mut notice = |bytes: &[u8]| {
        engine.feed(bytes).find_map(|event| match event {
            EngineEvent::Notice(notice) => Some(notice),
            _ => None,
        })
    };
    assert_eq!(notice(b"\x1b]9;Bui"), None);
    assert_eq!(
        notice(b"ld complete\x07"),
        Some(TerminalNotice {
            title: None,
            body: Some("Build complete".into())
        })
    );

    let osc777 = b"\x1b]777;notify;Build;Finished\x1b\\";
    assert_eq!(
        notice(osc777),
        Some(TerminalNotice {
            title: Some("Build".into()),
            body: Some("Finished".into())
        })
    );
    assert_eq!(notice(b"\x1b]9;4;1;60\x07"), None);

    let mut view = Emulator::try_new()?;
    for event in [
        TerminalEvent::Output(osc777.to_vec()),
        TerminalEvent::Replay(osc777.to_vec()),
    ] {
        assert!(matches!(view.apply(event)?, Update::Paint(reply) if reply.is_empty()));
    }
    Ok(())
}

#[test]
fn pane_title_follows_program_then_terminal_title() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    assert_eq!(terminal.pane_name(), None);

    terminal.feed(b"\x1b]2;Edit");
    assert_eq!(terminal.pane_name(), None);
    terminal.feed(b"or\x1b\\");
    assert_eq!(terminal.pane_name(), Some("Editor"));

    let program = Decoder::default().receive(
        b'm',
        br#"{"app":"Claude Code","title":"Review the changes","state":"working"}"#.to_vec(),
    )?;
    terminal.apply(program.expect("program report"))?;
    terminal.feed(b"\x1b]0;Shell\x07");
    assert_eq!(terminal.pane_name(), Some("Claude Code"));

    terminal.apply(TerminalEvent::Program(ProgramStatus::default()))?;
    assert_eq!(terminal.pane_name(), Some("Shell"));

    let mut attached = Emulator::try_new()?;
    attached.apply_snapshot(SnapshotMarker::Screen, first_screen(terminal.term.get())?)?;
    assert_eq!(attached.pane_name(), Some("Shell"));

    terminal.apply(TerminalEvent::Reset)?;
    assert_eq!(terminal.pane_name(), None);

    Ok(())
}

#[test]
fn incremental_rows_match_a_full_frame() -> Result<()> {
    let mut incremental = Emulator::try_new()?;
    let mut full = Emulator::try_new()?;
    for terminal in [&mut incremental, &mut full] {
        terminal.resize(GridSize {
            columns: 20,
            rows: 4,
        })?;
    }

    for input in [
        "first\r\n\x1b[31msecond\x1b[0m\r\nthird\r\nfourth",
        "\x1b[2;1H\x1b[2Ksecond changed",
        "\x1b[1;5H",
        "\x1b[1;4r\x1b[4;1H\r\nscroll",
        "\x1b[2;3r\x1b[3;1H\r\nregion",
        "\x1b[?25l\x1b[?1049hwide 界 e\u{301}",
        "\x1b[?1049l\x1b[?25h\x1b[?5h",
        "\x1b[?5l\x1b]11;#002244\x07",
        "\x1b[31mold palette\x1b]4;1;#e3e3e3\x07",
        "\x1b[2J\x1b[Hclear",
    ] {
        incremental.feed(input.as_bytes());
        full.feed(input.as_bytes());
        full.state = screen::render_state()?;
        assert_eq!(incremental.screen()?, full.screen()?, "input {input:?}");
    }

    for (grid, scroll) in [
        (
            GridSize {
                columns: 13,
                rows: 4,
            },
            -3,
        ),
        (
            GridSize {
                columns: 13,
                rows: 9,
            },
            0,
        ),
        (
            GridSize {
                columns: 43,
                rows: 2,
            },
            3,
        ),
    ] {
        for terminal in [&mut incremental, &mut full] {
            terminal.resize(grid)?;
            terminal.scroll(scroll);
        }

        full.state = screen::render_state()?;
        assert_eq!(incremental.screen()?, full.screen()?);
    }

    Ok(())
}

#[test]
fn a_new_attachment_matches_the_live_terminal_across_snapshot_boundaries() -> Result<()> {
    for alternate in [false, true] {
        let mut live = Emulator::try_new()?;
        live.resize(GridSize {
            columns: 32,
            rows: 5,
        })?;
        live.feed(b"\x1b]2;Build\x07\x1b[?2004h");

        for line in 0..160 {
            live.feed(format!("\x1b[32m{line:03}\x1b[0m 界 e\u{301}\r\n").as_bytes());
        }

        if alternate {
            live.feed(b"\x1b[?1049h\x1b[?25l\x1b[3;4H\x1b[7mAlternate screen\x1b[0m");
        }

        let host = live.term.get();
        let mut attached = attach(host)?;
        assert_eq!(attached.screen()?, live.screen()?);
        assert_eq!(attached.pane_name(), live.pane_name());
        assert_eq!(attached.paste("next command")?, live.paste("next command")?);

        let continuation = "\x1b[?1049l\x1b[?25h\r\nResize 🦀\x1b[6n";
        let live_replies = live.feed(continuation.as_bytes());
        let replies: Vec<_> = continuation
            .bytes()
            .flat_map(|byte| attached.feed(&[byte]))
            .collect();
        assert_eq!(replies, live_replies);

        for terminal in [&mut attached, &mut live] {
            terminal.resize(GridSize {
                columns: 24,
                rows: 6,
            })?;
            terminal.scroll(-80);
            assert!(terminal.scroll_pixels(3., 14.));
        }

        assert_eq!(attached.scroll_position()?, live.scroll_position()?);
        assert_eq!(attached.screen()?, live.screen()?);
        assert_eq!(attached.scroll_offset(), 3.);
        assert_eq!(live.scroll_offset(), 3.);
    }

    Ok(())
}

#[test]
fn complex_graphemes_keep_their_terminal_columns() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 20,
        rows: 4,
    })?;
    terminal.feed("AB界CDe\u{301}FG".as_bytes());

    let screen = terminal.screen()?;
    let spans: Vec<_> = screen
        .spans()
        .map(|span| {
            (
                span.x,
                span.cells,
                span.text.as_str(),
                span.force_cell_width,
            )
        })
        .collect();

    assert_eq!(
        spans,
        [
            (0, 2, "AB", true),
            (2, 2, "界", false),
            (4, 2, "CD", true),
            (6, 1, "e\u{301}", false),
            (7, 2, "FG", true),
        ],
    );

    Ok(())
}

#[test]
fn text_runs_preserve_erased_backgrounds_and_selected_gaps() -> Result<()> {
    let colors = theme::TerminalColors {
        auto_contrast: false,
        ..Default::default()
    };
    let mut terminal = Emulator::with_colors(colors.clone())?;
    terminal.resize(GridSize {
        columns: 24,
        rows: 4,
    })?;

    terminal.feed(
        concat!(
            "\x1b[38;2;30;150;230mab",
            "\x1b[0;41m\x1b[2X\x1b[2C",
            "\x1b[48;2;16;32;48m\x1b[2X\x1b[2C",
            "\x1b[0;38;2;30;150;230me\u{301}界",
            "\x1b[0m\x1b[3Cdone",
        )
        .as_bytes(),
    );

    let screen = terminal.screen()?;
    assert_eq!(screen.grid_text(), "ab    e\u{301}界   done");

    let background = |frame: &screen::Screen, column| {
        frame
            .spans()
            .find(|span| (span.x..span.x + span.cells).contains(&column))
            .map(|span| span.bg)
    };

    for span in screen.spans().filter(|span| matches!(span.x, 0 | 6 | 7)) {
        assert_eq!(span.fg, 0x1e_96_e6);
    }

    assert_eq!(background(&screen, 2), Some(DARK_ANSI[1]));
    assert_eq!(background(&screen, 4), Some(0x10_20_30));
    assert_eq!(background(&screen, 10), None);

    terminal.start_selection(3, 0, false)?;
    terminal.extend_selection(12, 0)?;
    let selected = terminal.screen()?;
    assert_eq!(background(&selected, 2), Some(DARK_ANSI[1]));
    for x in 3..=12 {
        assert_eq!(background(&selected, x), Some(colors.selection_background));
    }
    assert_eq!(background(&selected, 13), Some(colors.background));

    terminal.clear_selection()?;
    assert_eq!(terminal.screen()?, screen);

    Ok(())
}

#[test]
fn selection_does_not_change_other_cells_in_a_faint_inverse_run() -> Result<()> {
    let colors = theme::TerminalColors {
        auto_contrast: false,
        ..Default::default()
    };
    let mut terminal = Emulator::with_colors(colors.clone())?;
    terminal.feed(b"\x1b[2;7;38;2;30;50;80;48;2;180;200;220mabcdef");

    let original = terminal.screen()?;
    let run = original.spans().next().unwrap();
    assert_eq!(run.text, "abcdef");
    assert_eq!(run.bg, 0x1e_32_50);
    assert_eq!(run.fg, theme::faint(0xb4_c8_dc, run.bg));

    terminal.start_selection(2, 0, false)?;
    terminal.extend_selection(3, 0)?;
    let selected = terminal.screen()?;
    let paint: Vec<_> = selected
        .spans()
        .map(|s| (s.text.as_str(), s.fg, s.bg))
        .collect();

    assert_eq!(
        paint,
        [
            ("ab", run.fg, run.bg),
            (
                "cd",
                colors.selection_foreground,
                colors.selection_background
            ),
            ("ef", run.fg, run.bg),
        ]
    );

    terminal.clear_selection()?;
    assert_eq!(terminal.screen()?, original);

    Ok(())
}

#[test]
fn underline_color_does_not_split_plain_strikethrough_text() -> Result<()> {
    let mut term = Emulator::try_new()?;
    term.feed(b"\x1b[9;58:5:1ma\x1b[58:5:2mb");
    let frame = term.screen()?;
    let mut spans = frame.spans();
    let run = spans.next().unwrap();
    assert_eq!(run.text, "ab");
    assert!(run.decoration.unwrap().strikethrough);
    assert!(spans.next().is_none());
    Ok(())
}

#[test]
fn text_decorations_keep_distinct_runs_and_colors_across_replay() -> Result<()> {
    let mut term = Emulator::try_new()?;
    term.feed(
        b"a\x1b[4m b \x1b[4:2;58:2::18:52:86mc\x1b[4:3;58:5:4md\x1b[0;9me\x1b[0;53mf\x1b[0mg",
    );

    let screen = term.screen()?;
    let runs: Vec<_> = screen
        .spans()
        .map(|s| (s.text.as_str(), s.decoration))
        .collect();

    assert_eq!(runs.len(), 7);
    assert_eq!(runs[0], ("a", None));
    assert_eq!(runs[1].0, " b ");
    for (index, style, color) in [
        (1, UnderlineStyle::Single, None),
        (2, UnderlineStyle::Double, Some(0x12_34_56)),
        (3, UnderlineStyle::Curly, Some(DARK_ANSI[4])),
    ] {
        assert_eq!(
            runs[index].1.unwrap().underline,
            Some(Underline { style, color })
        );
    }
    assert!(runs[4].1.unwrap().strikethrough);
    assert!(runs[5].1.unwrap().overline);
    assert_eq!(runs[6], ("g", None));

    let mut attached = Emulator::try_new()?;
    attached.apply_snapshot(SnapshotMarker::Screen, first_screen(term.term.get())?)?;
    assert!(screen.spans().eq(attached.screen()?.spans()));

    Ok(())
}

#[test]
fn scroll_fractions_stop_at_the_history_edges() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 70,
        rows: 3,
    })?;
    terminal.feed(b"L0\r\nL1\r\nL2\r\nL3\r\nL4");

    for fraction in [0., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert!(!terminal.scroll_by(ScrollbackAmount::PageFraction(fraction)));
    }

    assert!(terminal.scroll_by(ScrollbackAmount::PageFraction(-f32::EPSILON)));
    assert_eq!(terminal.scroll_position()?, (1, 2));
    assert!(terminal.scroll_by(ScrollbackAmount::PageFraction(f32::MIN)));
    assert_eq!(terminal.scroll_position()?, (0, 2));
    assert!(terminal.scroll_by(ScrollbackAmount::PageFraction(f32::MAX)));
    assert_eq!(terminal.scroll_position()?, (2, 2));

    Ok(())
}

#[test]
fn line_scrollback_preserves_the_viewport_during_output() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 70,
        rows: 3,
    })?;
    terminal.feed(b"L0\r\nL1\r\nL2\r\nL3\r\nL4");
    assert_eq!(terminal.scroll_position()?, (2, 2));

    let screen = terminal.screen()?;
    let (row, first) = screen.paint_spans(false).next().unwrap();
    assert_eq!((row, first.text.as_str()), (0, "L2"));
    assert_eq!(terminal.scroll_position()?, (2, 2));

    terminal.scroll(-2);
    terminal.feed(b"\r\nL5");
    let screen = terminal.screen()?;
    let (row, first) = screen.paint_spans(false).next().unwrap();
    assert_eq!((row, first.text.as_str()), (0, "L0"));
    assert_eq!(terminal.scroll_position()?, (0, 3));
    assert!(!terminal.scroll_to_edge(ScrollbackEdge::Top));

    terminal.scroll(1);
    assert!(terminal.scroll_to_edge(ScrollbackEdge::Top));
    assert_eq!(terminal.scroll_position()?.0, 0);

    assert!(terminal.scroll_to_edge(ScrollbackEdge::Bottom));
    assert_eq!(terminal.screen()?.spans().next().unwrap().text, "L3");
    assert!(!terminal.scroll_to_edge(ScrollbackEdge::Bottom));

    Ok(())
}

#[test]
fn prompt_navigation_uses_shell_marks_in_scrollback() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 40,
        rows: 3,
    })?;

    for prompt in ["First", "Second", "Third"] {
        let command = format!(
            "\x1b]133;A\x07{prompt}> \x1b]133;B\x07echo\r\n\x1b]133;C\x07output\r\nmore\r\n\x1b]133;D;0\x07"
        );
        terminal.feed(command.as_bytes());
    }

    for prompt in ["Third", "Second", "First"] {
        assert!(terminal.jump_to_prompt(true)?, "expected {prompt}");
        let screen = terminal.screen()?;
        let top = &screen.spans().next().unwrap().text;
        assert!(top.starts_with(prompt), "expected {prompt}, got {top}");
    }
    assert!(!terminal.jump_to_prompt(true)?);

    assert!(terminal.jump_to_prompt(false)?);
    assert!(
        terminal
            .screen()?
            .spans()
            .next()
            .unwrap()
            .text
            .starts_with("Second>")
    );

    Ok(())
}

#[test]
fn next_prompt_from_final_multiline_prompt_returns_to_live_output() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 40,
        rows: 3,
    })?;
    terminal.feed(
        b"\x1b]133;P;k=i\x07prompt\r\n\x1b]133;P;k=c\x07continued\r\ncontinued\r\ncontinued\r\ncontinued\r\ncontinued\r\ncontinued",
    );

    let (_, bottom) = terminal.scroll_position()?;
    terminal.scroll_to_row(1);
    assert_eq!(terminal.scroll_position()?.0, 1);

    assert!(terminal.jump_to_prompt(false)?);
    assert_eq!(terminal.scroll_position()?.0, bottom);

    Ok(())
}

fn wheel(view: &mut Emulator, position: (f32, f32)) -> Result<Vec<u8>> {
    use crate::input::encode_mouse;
    Ok(encode_mouse(
        view.term.get(),
        terminal::MouseAction::Wheel(1),
        position,
        0,
    )?)
}

#[test]
fn pixel_mouse_reports_follow_a_restored_grid() -> Result<()> {
    let mut host = Emulator::try_new()?;
    let cell = CellSize::new(8, 16).unwrap();
    host.resize_with_cells(
        GridSize {
            columns: 32,
            rows: 8,
        },
        cell,
    )?;
    host.feed(b"\x1b[?1000h\x1b[?1016h");

    let mut client = Emulator::try_new()?;
    client.apply_snapshot(SnapshotMarker::Screen, first_screen(host.term.get())?)?;
    assert_eq!(client.screen()?.cell_pixels, cell);
    assert_eq!(wheel(&mut client, (2., 2.))?, b"\x1b[<65;16;32M");

    client.apply(TerminalEvent::Resized(
        GridSize {
            columns: 40,
            rows: 10,
        }
        .try_into()
        .map(|grid: Geometry| grid.with_cells(8, 16).unwrap())
        .unwrap(),
    ))?;
    assert_eq!(client.screen()?.cell_pixels, cell);
    assert_eq!(
        wheel(&mut client, (f32::MAX, f32::MAX))?,
        b"\x1b[<65;319;159M"
    );
    wheel(&mut client, (f32::NAN, 1.))
        .expect_err("nonfinite coordinates cannot reach the mouse encoder");

    client.apply(TerminalEvent::Reset)?;
    assert_eq!(client.screen()?.cell_pixels, cell);
    assert_eq!(
        client.dimensions(),
        GridSize {
            columns: 40,
            rows: 10
        }
    );

    Ok(())
}

#[test]
fn a_full_width_editor_colors_its_frame_but_a_status_line_does_not() -> Result<()> {
    let mut term = Emulator::try_new()?;
    term.resize(GridSize {
        columns: 40,
        rows: 12,
    })?;
    let default = term.screen()?.background;

    term.feed(b"\x1b[?1049h\x1b[48;2;20;21;27m\x1b[2K");
    assert_eq!(term.screen()?.margin_background(), default);

    term.feed(b"\x1b[2J\x1b[12;1H\x1b[48;2;42;43;44m\x1b[2K");
    let editor = term.screen()?;
    assert_eq!(editor.margin_background(), 0x14_15_1b);
    assert_eq!(editor.background, default);

    term.start_selection(0, 0, false)?;
    term.extend_selection(39, 10)?;
    let selected = term.screen()?;
    assert_ne!(selected.spans().next().unwrap().bg, 0x14_15_1b);
    assert_eq!(selected.margin_background(), 0x14_15_1b);

    term.clear_selection()?;
    term.feed(b"\x1b[0m\x1b[?1049l");
    assert_eq!(term.screen()?.margin_background(), default);

    Ok(())
}

#[test]
fn only_full_width_application_fills_reach_the_edge() -> Result<()> {
    let mut term = Emulator::try_new()?;
    term.resize(GridSize {
        columns: 10,
        rows: 6,
    })?;

    term.feed(
        concat!(
            "\x1b[48;2;20;21;27m\x1b[2K\x1b[1mTitle\x1b[9G界",
            "\x1b[2;10H ",
            "\x1b[3;1H\x1b[2K\x1b[3;5H\x1b[0m ",
            "\x1b[4;1H\x1b[48;2;20;21;27m\x1b[2K\x1b[4;5H\x1b[45m ",
            "\x1b[5;1H\x1b[0;7;38;2;42;43;44m0123456789\x1b[0m",
        )
        .as_bytes(),
    );

    let fills = |term: &mut Emulator| -> Result<Vec<_>> {
        Ok(term.screen()?.solid_backgrounds(false).collect())
    };
    let expected = [(0, 0x14_15_1b), (4, 0x2a_2b_2c)];
    assert_eq!(fills(&mut term)?, expected);

    term.start_selection(0, 0, false)?;
    term.extend_selection(9, 5)?;
    assert_eq!(fills(&mut term)?, expected);
    assert_eq!(term.screen()?.fill_end(0, 0x14_15_1b), None);

    term.clear_selection()?;
    term.feed(b"\x1b[2J");
    assert_eq!(fills(&mut term)?, []);

    Ok(())
}

#[test]
fn a_solid_row_below_the_grid_paints_only_during_partial_scroll() -> Result<()> {
    let mut term = Emulator::try_new()?;
    term.resize(GridSize {
        columns: 10,
        rows: 3,
    })?;
    term.feed(b"A\r\nB\r\nC\r\n\x1b[48;2;20;21;27m\x1b[2K");

    term.scroll(-1);
    let screen = term.screen()?;
    assert_eq!(screen.solid_backgrounds(false).next(), None);
    assert_eq!(screen.solid_backgrounds(true).next(), Some((3, 0x14_15_1b)));
    Ok(())
}

#[test]
fn an_application_can_use_the_selection_color_for_its_background() -> Result<()> {
    let mut term = Emulator::with_colors(theme::TerminalColors {
        selection_background: 0x14_15_1b,
        ..Default::default()
    })?;

    term.feed(b"\x1b[48;2;20;21;27m\x1b[2J");
    assert_eq!(term.screen()?.margin_background(), 0x14_15_1b);
    Ok(())
}

#[test]
fn click_tracking_does_not_request_motion() -> Result<()> {
    let mut view = Emulator::try_new()?;
    for (mode, hover, drag) in [
        (1000, false, false),
        (1002, false, true),
        (1003, true, true),
    ] {
        view.feed(format!("\x1b[?{mode}h").as_bytes());
        assert_eq!(view.tracks_motion(false)?, hover);
        assert_eq!(view.tracks_motion(true)?, drag);
        view.feed(format!("\x1b[?{mode}l").as_bytes());
        assert!(!view.tracks_motion(true)?);
    }
    Ok(())
}

#[test]
fn wheel_uses_the_application_requested_protocol() -> Result<()> {
    use terminal::{Intent, MouseAction};

    let mut engine = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
    let arrows = || Intent::ScrollArrows(-2);
    assert_eq!(engine.admit(arrows())?, Some(Vec::new()));
    drop(engine.feed(b"\x1b[?1049h\x1b[?1007h\x1b[?1h"));
    assert_eq!(engine.admit(arrows())?, Some(b"\x1bOA\x1bOA".to_vec()));
    drop(engine.feed(b"\x1b[?1000h\x1b[?1006h"));
    assert_eq!(engine.admit(arrows())?, Some(Vec::new()));
    let mouse = Intent::Mouse {
        action: MouseAction::Wheel(1),
        position: (0.5, 0.25),
        modifiers: 0,
    };
    assert_eq!(engine.admit(mouse)?, Some(b"\x1b[<65;1;1M".to_vec()));
    Ok(())
}

#[test]
fn a_snapshot_uses_the_attaching_clients_selection_and_colors() -> Result<()> {
    let mut host = Emulator::try_new()?;
    host.feed(b"text");

    let colors = theme::TerminalColors {
        light: true,
        cursor: 0xab_cd_ef,
        background: 0xff_ff_ff,
        foreground: 0x10_10_10,
        ..theme::TerminalColors::default()
    };
    let mut client = Emulator::with_colors(colors.clone())?;

    client.apply_snapshot(SnapshotMarker::Screen, first_screen(host.term.get())?)?;
    let screen = client.screen()?;
    assert_eq!(screen.background, colors.background);
    assert_eq!(screen.cursor_color, 0xab_cd_ef);
    assert_eq!(screen.spans().next().unwrap().fg, colors.foreground);

    client.start_selection(0, 0, false)?;
    client.extend_selection(2, 0)?;
    let screen = client.screen()?;
    let selected = screen.spans().next().unwrap();
    assert_eq!(
        (selected.fg, selected.bg),
        (colors.selection_foreground, colors.selection_background)
    );

    Ok(())
}

#[test]
fn palette_reload_recolors_existing_content_and_survives_replay() -> Result<()> {
    let output = b"\x1b[31mred\x1b[38;5;200mindexed\x1b[38;2;1;2;3mrgb";
    let mut terminal = Emulator::try_new()?;
    terminal.feed(output);
    terminal.screen()?;

    let mut colors = theme::TerminalColors::default();
    colors.palette.insert(1, 0x55_aa_33);
    colors.palette.insert(200, 0x88_77_66);
    terminal.set_colors(&colors)?;

    for replay in [false, true] {
        if replay {
            terminal.apply(TerminalEvent::Reset)?;
            terminal.apply(TerminalEvent::Replay(output.to_vec()))?;
        }

        let screen = terminal.screen()?;
        let spans: Vec<_> = screen
            .spans()
            .map(|span| (span.text.as_str(), span.fg))
            .collect();
        assert_eq!(
            spans,
            [
                ("red", 0x55_aa_33),
                ("indexed", 0x88_77_66),
                ("rgb", 0x01_02_03)
            ]
        );
    }

    Ok(())
}

#[test]
fn synchronized_output_matches_lean() {
    use crate::FrameUpdate;
    use std::time::{Duration, Instant};
    let traces = include_str!("../tests/fixtures/frames.txt");
    let traces = traces
        .strip_prefix("reset\n")
        .expect("initial frame scenario");
    let mut observations = 0;
    for trace in traces.split("reset\n") {
        let mut terminal = Emulator::try_new().unwrap();
        let start = Instant::now();
        for line in trace.lines() {
            let mut fields = line.split_ascii_whitespace();
            let millis = fields.next().unwrap().parse().unwrap();
            let command = fields.next().unwrap();
            match command {
                "begin" => {
                    terminal.feed(b"\x1b[?2026h");
                }
                "end" => {
                    terminal.feed(b"\x1b[?2026l");
                }
                "restart" => {
                    terminal.feed(b"\x1b[?2026l\x1b[?2026h");
                }
                "write" => {}
                "eof" => {
                    terminal.apply(TerminalEvent::Released).unwrap();
                    assert!(!terminal.synchronized_output().unwrap());
                }
                other => panic!("unexpected operation {other}"),
            }
            if command != "eof" {
                terminal.feed(b"x");
            }
            let now = start + Duration::from_millis(millis);
            let expected = match fields.next().unwrap() {
                "release" => None,
                due => Some(Duration::from_millis(due.parse().unwrap())),
            };
            let actual = match terminal.frame(now).unwrap() {
                FrameUpdate::Ready(_) => None,
                FrameUpdate::Deferred(deadline) => Some(deadline.duration_since(start)),
                FrameUpdate::Unchanged => panic!("lost output at {line} in {trace}"),
            };
            assert_eq!(actual, expected, "deadline mismatch at {line} in\n{trace}");
            observations += 1;
        }
    }
    assert_eq!(observations, 178);
}

#[test]
fn terminal_progress_uses_ghostty_events_in_order() -> Result<()> {
    use kade_protocol::api::activity::TerminalProgress::{Failed, Indeterminate, Paused, Running};
    let mut engine = Engine::try_new(GridSize::INITIAL, CellSize::default())?;
    let reports: Vec<_> =
        b"\x1b]9;4;1;42\x07\x1b]9;4;4;55\x07\x1b]9;4;2;60\x07\x1b]9;4;3\x07\x1b]9;4;0\x07"
            .chunks(3)
            .flat_map(|fragment| {
                engine
                    .feed(fragment)
                    .filter_map(|event| match event {
                        EngineEvent::Progress(value) => Some(value),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
    assert_eq!(
        reports,
        [
            Some(Running(42)),
            Some(Paused(Some(55))),
            Some(Failed(Some(60))),
            Some(Indeterminate),
            None
        ]
    );
    Ok(())
}
