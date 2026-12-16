//! Check that syntax highlighting resumes in the correct scope after a long line.

use kade_preview::Content;
use kade_preview::text::{Document, Style};

fn document(name: &str, text: &str) -> Document {
    let Content::Document(doc) = kade_preview::decode(name, text.as_bytes(), &[])
        .expect("Test input is valid text")
        .content
    else {
        panic!("expected a formatted document for {name}");
    };

    doc
}

#[test]
fn a_long_line_comment_keeps_the_next_line_highlighted() {
    for (name, marker, code) in [
        ("sample.rs", "//", "fn next() { let n: usize = 1; }"),
        ("sample.py", "#", "def next(): return 42"),
    ] {
        let styles = |doc: &Document| {
            doc.lines
                .last()
                .unwrap()
                .spans
                .iter()
                .map(|span| (span.text.clone(), span.style))
                .collect::<Vec<_>>()
        };

        let expected = styles(&document(name, &format!("{marker} short\n{code}\n")));
        assert!(expected.iter().any(|(_, style)| *style == Style::Keyword));

        for (body, newline) in [("x".repeat(1100), "\n"), ("café 界 ".repeat(220), "\r\n")] {
            let comment = format!("{marker} {body}");
            let doc = document(name, &format!("{comment}{newline}{code}{newline}"));

            let first = &doc.lines[0].spans;
            assert_eq!(first.len(), 1);
            assert_eq!(first[0].style, Style::Plain);
            assert_eq!(first[0].text, comment);
            assert_eq!(styles(&doc), expected);
        }
    }
}

#[test]
fn a_long_line_does_not_restart_inside_a_string_or_block_comment() {
    for opening in ["/*", "let text = r#\""] {
        let line = format!("// {}", "x".repeat(1100));
        let doc = document(
            "sample.rs",
            &format!("{opening}\n{line}\nfn still_not_code() {{}}\n"),
        );

        assert!(
            doc.lines[2]
                .spans
                .iter()
                .all(|span| span.style == Style::Plain)
        );
    }
}

#[test]
fn markdown_preserves_empty_headings_and_code_without_extra_paragraphs() {
    use kade_preview::text::Kind;

    let source = "#\n\n> text\n\n~~~rust ignore\nfn main() {}\n\n~~~\n\n- item\n\n---\n";
    let doc = document("output.md", source);
    let kinds: Vec<_> = doc.lines.iter().map(|line| line.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::Heading(1),
            Kind::Quote,
            Kind::Code,
            Kind::Code,
            Kind::Item,
            Kind::Rule
        ]
    );
    assert_eq!(doc.lines[0].spans.len(), 0);
    assert_eq!(doc.lines[1].spans[0].text, "text");
    assert!(
        doc.lines[2]
            .spans
            .iter()
            .any(|span| span.style == Style::Keyword)
    );
    assert_eq!(doc.lines[3].spans.len(), 0);
    assert_eq!(doc.lines[4].spans[0].text, "• item");
}

#[test]
fn markdown_keeps_empty_cells_and_falls_back_to_plain_text_above_the_limit() {
    use kade_preview::text::Kind;

    let header = "| A | B |\n| - | - |\n";
    let row = "| x | |\n";
    let mut source = format!("{header}{}", row.repeat(255));
    let doc = document("table.md", &source);
    assert_eq!(doc.lines.len(), 512);
    assert_eq!(
        doc.lines[511].kind,
        Kind::Cell {
            header: false,
            first: false
        }
    );
    assert_eq!(doc.lines[511].spans.len(), 0);

    source.push_str(row);
    let preview = kade_preview::decode("table.md", source.as_bytes(), &[]).unwrap();
    assert!(matches!(preview.content, Content::Text(text) if text == source));
}
