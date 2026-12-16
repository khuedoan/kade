//! Convert Markdown, tab-separated values and source code into styled lines.

mod code;
mod markdown;

const MAX_TABLE_CELLS: usize = 512;

/// A sequence of text rows and table cells in reading order.
#[derive(Debug, Clone)]
pub struct Document {
    /// Each table cell occupies one entry, including empty cells.
    pub lines: Vec<Line>,
}

/// One logical line before the view applies wrapping or horizontal scrolling.
#[derive(Debug, Clone)]
pub struct Line {
    /// Block layout to use for all spans on this line.
    pub kind: Kind,
    /// Adjacent runs in display order. A blank line can have no spans.
    pub spans: Vec<Span>,
}

/// A text run with a single display style.
#[derive(Debug, Clone)]
pub struct Span {
    /// Literal content to draw after parsing any markup.
    pub text: String,
    /// Role used to select the theme color and font.
    pub style: Style,
}

/// Block structure shared by the parser and file view.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Kind {
    /// Ordinary paragraph text.
    Body,
    /// A list entry with a marker or number.
    Item,
    /// One cell in a table.
    Cell {
        /// Use the table heading style.
        header: bool,
        /// Start a new row before this cell.
        first: bool,
    },
    /// Markdown heading level, starting at one.
    Heading(u8),
    /// Indented quotation.
    Quote,
    /// A source line or a line inside a code block.
    Code,
    /// A horizontal separator between blocks.
    Rule,
}

/// Text roles for Markdown and source highlighting. The active theme sets their colors.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Style {
    /// Text without emphasis or a recognized token class.
    Plain,
    /// Strong emphasis in Markdown.
    Strong,
    /// Italic emphasis in Markdown.
    Emphasis,
    /// Code within a paragraph.
    InlineCode,
    /// The visible label of a Markdown link.
    Link,
    /// A source comment, including its delimiters.
    Comment,
    /// Text inside a string literal.
    String,
    /// Language keywords and built-in constants.
    Keyword,
    /// A numeric literal in source code.
    Number,
    /// Names of declared or built-in functions.
    Function,
    /// Type names, including class and structure names.
    Type,
}

pub(crate) fn render(name: &str, text: &str) -> Option<Document> {
    let filename = name.rsplit('/').next().unwrap_or(name);
    let extension = filename.rsplit_once('.').map(|(_, extension)| extension);

    if extension.is_some_and(|extension| extension.eq_ignore_ascii_case("tsv")) {
        return render_tsv(text);
    }

    if extension.is_some_and(|extension| {
        ["md", "markdown", "mdown", "mkd"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    }) {
        return markdown::render(text);
    }

    code::render(filename, extension, text)
}

fn render_tsv(text: &str) -> Option<Document> {
    let columns = text.lines().next()?.split('\t').count();
    if !(2..=MAX_TABLE_CELLS).contains(&columns) {
        return None;
    }

    let mut lines = Vec::new();
    for (row, value) in text.lines().enumerate() {
        if row >= MAX_TABLE_CELLS / columns || value.split('\t').count() != columns {
            return None;
        }

        for (column, value) in value.split('\t').enumerate() {
            let mut spans = Vec::new();
            push_span(&mut spans, value, Style::Plain);
            lines.push(Line {
                kind: Kind::Cell {
                    header: row == 0,
                    first: column == 0,
                },
                spans,
            });
        }
    }

    Some(Document { lines })
}

fn push_span(spans: &mut Vec<Span>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }

    if let Some(last) = spans.last_mut().filter(|last| last.style == style) {
        last.text.push_str(text);
    } else {
        spans.push(Span {
            text: text.to_owned(),
            style,
        });
    }
}
