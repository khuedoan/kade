//! Check file candidates against actual terminal cells, link targets and scrollback.

use anyhow::Result;
use kade_terminal::{Emulator, GridSize, PreviewCandidate, TerminalLink};

fn candidate(path: &str, pointed: bool, explicit: bool) -> PreviewCandidate {
    PreviewCandidate {
        path: path.to_owned(),
        pointed,
        explicit,
    }
}

#[test]
fn picker_includes_the_exposed_part_of_the_next_row() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 48,
        rows: 3,
    })?;
    terminal.feed(
        "\r\n\r\n\r\n/tmp/plain.pdf \x1b]8;;file:///tmp/second%20file\x07界\x1b]8;;\x07".as_bytes(),
    );

    terminal.scroll(-1);
    assert_eq!(terminal.preview_candidates(None)?, []);

    assert!(terminal.scroll_pixels(4., 14.));
    let targets = [
        candidate("/tmp/plain.pdf", false, false),
        candidate("/tmp/second file", true, true),
    ];
    assert_eq!(terminal.preview_candidates(Some((16, 3)))?, targets);
    assert_eq!(
        terminal.link_at(16, 3),
        Some(TerminalLink::File("/tmp/second file".into()))
    );

    assert!(terminal.scroll_pixels(10., 14.));
    assert_eq!(terminal.preview_candidates(Some((16, 2)))?, targets);
    assert_eq!(terminal.link_at(16, 3), None);

    Ok(())
}

#[test]
fn a_wrapped_path_requires_both_visible_rows() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 12,
        rows: 3,
    })?;
    terminal.feed(b"\r\n\r\n/tmp/long-file.pdf");

    terminal.scroll(-1);
    assert_eq!(terminal.preview_candidates(None)?, []);

    assert!(terminal.scroll_pixels(1., 14.));
    assert_eq!(
        terminal.preview_candidates(Some((1, 3)))?,
        [candidate("/tmp/long-file.pdf", true, false)]
    );

    Ok(())
}

#[test]
fn lists_plain_and_explicit_targets_in_screen_order() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 80,
        rows: 4,
    })?;
    terminal.feed(
        b"Saved /tmp/first.pdf \x1b]8;id=report;file://localhost/tmp/second%20file\x1b\\second.pdf\x1b]8;;\x1b\\ report.pdf\r\n\
          \x1b]8;;file:///tmp/first.pdf\x07duplicate\x1b]8;;\x07 report.pdf",
    );

    assert_eq!(
        terminal.preview_candidates(Some((11, 1)))?,
        [
            candidate("Saved", false, false),
            candidate("/tmp/first.pdf", false, true),
            candidate("/tmp/second file", false, true),
            candidate("report.pdf", true, false),
        ]
    );

    assert_eq!(
        terminal.preview_candidates(Some((6, 1)))?,
        [
            candidate("Saved", false, false),
            candidate("/tmp/first.pdf", true, true),
            candidate("/tmp/second file", false, true),
            candidate("report.pdf", false, false),
        ]
    );

    assert_eq!(terminal.link_at(7, 0), None);
    assert_eq!(
        terminal.link_at(23, 0),
        Some(TerminalLink::File("/tmp/second file".into()))
    );

    Ok(())
}

#[test]
fn recognizes_shell_and_compiler_paths_without_their_punctuation() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 90,
        rows: 6,
    })?;

    terminal.feed(
        b"ls: cannot access '../my reports/final.pdf': No such file or directory\r\n\
          \x1b[31m--> src/lib.rs:12:4\x1b[0m\r\n\
          File \"./test cases (old)/run.py\", line 2\r\n\
          src/main.c(43,5): error\r\n\
          Output: (~/out/result), <Makefile.log>; /tmp/report\r\n\
          /src/main.rs:4:1 ./build/logs.txt /missing/file.txt .env Makefile",
    );

    assert_eq!(
        terminal.preview_candidates(Some((16, 1)))?,
        [
            candidate("ls", false, false),
            candidate("cannot", false, false),
            candidate("access", false, false),
            candidate("../my reports/final.pdf", false, false),
            candidate("No", false, false),
            candidate("such", false, false),
            candidate("file", false, false),
            candidate("or", false, false),
            candidate("directory", false, false),
            candidate("src/lib.rs", false, false),
            candidate("File", false, false),
            candidate("./test cases (old)/run.py", false, false),
            candidate("line", false, false),
            candidate("src/main.c", false, false),
            candidate("error", false, false),
            candidate("Output", false, false),
            candidate("~/out/result", false, false),
            candidate("Makefile.log", false, false),
            candidate("/tmp/report", false, false),
            candidate("/src/main.rs", false, false),
            candidate("./build/logs.txt", false, false),
            candidate("/missing/file.txt", false, false),
            candidate(".env", false, false),
            candidate("Makefile", false, false),
        ]
    );

    assert!(terminal.preview_candidates(Some((28, 0)))?[3].pointed);
    assert!(terminal.preview_candidates(Some((12, 1)))?[9].pointed);

    Ok(())
}

#[test]
fn ignores_urls_shell_expressions_and_non_file_osc_labels() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 95,
        rows: 4,
    })?;

    terminal.feed(
        b"https://example.org/log.txt file:///tmp/manual.pdf //example.org/book.pdf www.site.org/a.pdf\r\n\
          javascript:alert('/tmp/a.txt') data:text/html,foo.pdf user@host:/tmp/book.pdf\r\n\
          \"$HOME/notes.pdf\" ./foo/*.txt x@y.org 1.2.3 ./../ --output=/tmp/report.pdf\r\n\
          \x1b]8;;https://example.org\x07/tmp/web-label.pdf\x1b]8;;\x07 \
          \x1b]8;;file://other-host/tmp/file\x07remote.pdf\x1b]8;;\x07 keep.txt",
    );

    assert_eq!(
        terminal.preview_candidates(Some((4, 3)))?,
        [candidate("keep.txt", false, false)]
    );

    Ok(())
}

#[test]
fn maps_soft_wrapped_unicode_paths_to_their_terminal_cells() -> Result<()> {
    let mut terminal = Emulator::try_new()?;
    terminal.resize(GridSize {
        columns: 12,
        rows: 4,
    })?;
    terminal.feed("x '/tmp/猫 re\u{301}sume.pdf'".as_bytes());

    for pointer in [(8, 0), (9, 0), (0, 1), (1, 1)] {
        assert_eq!(
            terminal.preview_candidates(Some(pointer))?,
            [
                candidate("x", false, false),
                candidate("/tmp/猫 re\u{301}sume.pdf", true, false)
            ]
        );
    }

    for pointer in [(1, 0), (2, 0), (12, 1), (0, 4)] {
        assert_eq!(
            terminal.preview_candidates(Some(pointer))?,
            [
                candidate("x", false, false),
                candidate("/tmp/猫 re\u{301}sume.pdf", false, false)
            ]
        );
    }

    Ok(())
}
