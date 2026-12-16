//! Carry syntax state across code lines and fall back to plain text when limits apply.

use super::{Document, Kind, Line, Span, Style};
use std::sync::LazyLock;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxReference, SyntaxSet};

const MAX_HIGHLIGHT_LINE_BYTES: usize = 1024;
const MAX_SCOPE_DEPTH: usize = 64;
const MAX_SCOPE_OPS_PER_LINE: usize = 4096;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(SyntaxSet::load_defaults_newlines);

pub(super) fn render(filename: &str, extension: Option<&str>, text: &str) -> Option<Document> {
    let syntax = SYNTAXES
        .find_syntax_by_extension(filename)
        .or_else(|| extension.and_then(|extension| SYNTAXES.find_syntax_by_extension(extension)))
        .filter(|syntax| syntax.name != "Plain Text")?;

    Some(Document {
        lines: code_lines(text, Some(syntax)).collect(),
    })
}

pub(super) fn block<'source>(
    source: &'source str,
    language: Option<&str>,
) -> impl Iterator<Item = Line> + 'source {
    let syntax = language.and_then(|token| SYNTAXES.find_syntax_by_token(token));
    code_lines(source, syntax)
}

fn code_lines<'source>(
    text: &'source str,
    syntax: Option<&SyntaxReference>,
) -> impl Iterator<Item = Line> + 'source {
    let mut parser = syntax.map(ParseState::new);
    let mut scopes = ScopeStack::new();

    text.split_inclusive('\n').map(move |source| {
        let text = source
            .strip_suffix('\n')
            .map_or(source, |line| line.strip_suffix('\r').unwrap_or(line));
        let highlighted = parser
            .as_mut()
            .and_then(|parser| highlight_line(source, text, parser, &mut scopes));

        let spans = highlighted.unwrap_or_else(|| {
            parser = None;
            let mut spans = Vec::new();
            super::push_span(&mut spans, text, Style::Plain);
            spans
        });

        Line {
            kind: Kind::Code,
            spans,
        }
    })
}

fn highlight_line(
    source: &str,
    text: &str,
    parser: &mut ParseState,
    scopes: &mut ScopeStack,
) -> Option<Vec<Span>> {
    let shortened;
    let mut gap = None;
    let source = if source.len() > MAX_HIGHLIGHT_LINE_BYTES {
        let half = MAX_HIGHLIGHT_LINE_BYTES / 2;
        let left = source.floor_char_boundary(half - 1);
        let right = source.ceil_char_boundary(source.len() - half);
        if !source[left..right]
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '\t'))
        {
            return None;
        }

        gap = Some(left);
        shortened = format!("{} {}", &source[..left], &source[right..]);
        shortened.as_str()
    } else {
        source
    };

    let ops = parser.parse_line(source, &SYNTAXES).ok()?;
    if ops.len() > MAX_SCOPE_OPS_PER_LINE {
        return None;
    }

    let mut spans = Vec::new();
    let mut start = 0;
    let mut comment = false;

    for (end, op) in ops {
        let end = end.min(text.len());
        if let Some(at) = gap {
            if start < at && at < end {
                let line = Scope::new("comment.line").ok()?;
                comment = scopes
                    .as_slice()
                    .last()
                    .is_some_and(|&scope| line.is_prefix_of(scope));
            }
        } else if start < end {
            super::push_span(&mut spans, text.get(start..end)?, code_style(scopes));
        }

        scopes.apply(&op).ok()?;
        if scopes.len() > MAX_SCOPE_DEPTH {
            return None;
        }

        start = end;
    }

    if gap.is_some() {
        return comment.then(|| {
            vec![Span {
                text: text.to_owned(),
                style: Style::Plain,
            }]
        });
    }

    if start < text.len() {
        super::push_span(&mut spans, text.get(start..)?, code_style(scopes));
    }

    Some(spans)
}

fn code_style(scopes: &ScopeStack) -> Style {
    static STYLES: LazyLock<Vec<(Scope, Style)>> = LazyLock::new(|| {
        [
            ("comment", Style::Comment),
            ("string", Style::String),
            ("constant.character", Style::String),
            ("constant.numeric", Style::Number),
            ("constant.language", Style::Keyword),
            ("keyword", Style::Keyword),
            ("storage.type.function", Style::Keyword),
            ("storage.type", Style::Type),
            ("storage", Style::Keyword),
            ("entity.name.function", Style::Function),
            ("support.function", Style::Function),
            ("variable.function", Style::Function),
            ("entity.name.type", Style::Type),
            ("entity.name.struct", Style::Type),
            ("entity.name.class", Style::Type),
            ("support.type", Style::Type),
            ("support.class", Style::Type),
        ]
        .into_iter()
        .map(|(prefix, style)| (Scope::new(prefix).expect("valid scope prefix"), style))
        .collect()
    });

    scopes
        .as_slice()
        .iter()
        .rev()
        .find_map(|&scope| {
            STYLES
                .iter()
                .find_map(|&(prefix, style)| prefix.is_prefix_of(scope).then_some(style))
        })
        .unwrap_or(Style::Plain)
}
