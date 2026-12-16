//! Turn Markdown events into lines, including fenced code and bounded tables.

use super::{Document, Kind, Line, MAX_TABLE_CELLS, Span, Style, code};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::mem;

const MAX_LIST_INDENT: usize = 8;

#[derive(Clone, Copy)]
enum EmptyLine {
    Keep,
    Skip,
}

struct Markdown {
    document: Document,
    spans: Vec<Span>,
    heading: Option<u8>,
    quotes: usize,
    lists: Vec<Option<u64>>,
    styles: Vec<Style>,
}

impl Markdown {
    fn finish_line(&mut self, empty: EmptyLine) {
        if matches!(empty, EmptyLine::Skip) && self.spans.is_empty() {
            return;
        }

        let kind = match self.heading {
            Some(level) => Kind::Heading(level),
            None if self.quotes > 0 => Kind::Quote,
            None if !self.lists.is_empty() => Kind::Item,
            None => Kind::Body,
        };
        self.document.lines.push(Line {
            kind,
            spans: mem::take(&mut self.spans),
        });
    }

    fn write(&mut self, text: &str, style: Style) {
        for (index, part) in text.split('\n').enumerate() {
            if index > 0 {
                self.finish_line(EmptyLine::Keep);
            }
            super::push_span(&mut self.spans, part, style);
        }
    }

    fn start_item(&mut self) {
        self.finish_line(EmptyLine::Skip);
        let depth = self.lists.len().saturating_sub(1).min(MAX_LIST_INDENT);
        let indent = &"  ".repeat(depth);
        super::push_span(&mut self.spans, indent, Style::Plain);

        if let Some(Some(number)) = self.lists.last_mut() {
            super::push_span(&mut self.spans, &format!("{number}. "), Style::Plain);
            *number = number.saturating_add(1);
        } else {
            super::push_span(&mut self.spans, "• ", Style::Plain);
        }
    }
}

pub(super) fn render(text: &str) -> Option<Document> {
    let mut markdown = Markdown {
        document: Document { lines: Vec::new() },
        spans: Vec::new(),
        heading: None,
        quotes: 0,
        lists: Vec::new(),
        styles: Vec::new(),
    };

    let mut cells_left = MAX_TABLE_CELLS;
    let mut header = false;
    let mut first = false;
    let mut events = Parser::new_ext(text, Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES);

    while let Some(event) = events.next() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => markdown.heading = Some(level as u8),
            Event::End(TagEnd::Heading(_)) => {
                markdown.finish_line(EmptyLine::Keep);
                markdown.heading = None;
            }
            Event::Start(Tag::BlockQuote(_)) => {
                markdown.finish_line(EmptyLine::Skip);
                markdown.quotes += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                markdown.finish_line(EmptyLine::Skip);
                markdown.quotes -= 1;
            }

            Event::Start(tag @ (Tag::TableHead | Tag::TableRow)) => {
                header = matches!(tag, Tag::TableHead);
                first = true;
            }
            Event::End(TagEnd::TableCell) => {
                cells_left = cells_left.checked_sub(1)?;
                markdown.document.lines.push(Line {
                    kind: Kind::Cell { header, first },
                    spans: mem::take(&mut markdown.spans),
                });
                first = false;
            }

            Event::Start(Tag::List(number)) => markdown.lists.push(number),
            Event::End(TagEnd::List(_)) => {
                markdown.lists.pop();
            }
            Event::Start(Tag::Item) => markdown.start_item(),
            Event::End(TagEnd::Item | TagEnd::Paragraph | TagEnd::HtmlBlock) => {
                markdown.finish_line(EmptyLine::Skip);
            }

            Event::Start(Tag::CodeBlock(kind)) => {
                markdown.finish_line(EmptyLine::Skip);
                let language = match &kind {
                    CodeBlockKind::Fenced(info) => info.split_whitespace().next(),
                    CodeBlockKind::Indented => None,
                };

                let mut source = String::new();
                for event in events.by_ref() {
                    match event {
                        Event::End(TagEnd::CodeBlock) => break,
                        Event::Text(text) => source.push_str(&text),
                        _ => {}
                    }
                }

                markdown
                    .document
                    .lines
                    .extend(code::block(&source, language));
            }

            Event::Start(Tag::Emphasis) => markdown.styles.push(Style::Emphasis),
            Event::Start(Tag::Strong) => markdown.styles.push(Style::Strong),
            Event::Start(Tag::Link { .. }) => markdown.styles.push(Style::Link),
            Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Link) => {
                markdown.styles.pop();
            }

            Event::Code(text) => markdown.write(&text, Style::InlineCode),
            Event::Text(text) => {
                let style = markdown.styles.last().copied().unwrap_or(Style::Plain);
                markdown.write(&text, style);
            }
            Event::Html(text) | Event::InlineHtml(text) => markdown.write(&text, Style::Plain),
            Event::SoftBreak => markdown.write(" ", Style::Plain),
            Event::HardBreak => super::push_span(&mut markdown.spans, "\n", Style::Plain),
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                super::push_span(&mut markdown.spans, marker, Style::Plain);
            }
            Event::Rule => {
                markdown.finish_line(EmptyLine::Skip);
                markdown.document.lines.push(Line {
                    kind: Kind::Rule,
                    spans: Vec::new(),
                });
            }
            _ => {}
        }
    }

    markdown.finish_line(EmptyLine::Skip);
    Some(markdown.document)
}
