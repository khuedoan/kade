fn pattern_parts<'a>(
    request: CopyPath<'a>,
    path: &'a str,
    syntax: SelectionSyntax,
) -> Result<Vec<Part<'a>>, Error> {
    let (prefix, pattern) = match request {
        CopyPath::Absolute(_) => ("", path),
        CopyPath::Home(relative) => (path.strip_suffix(relative).ok_or(Error::Pattern)?, relative),
    };
    let mut parts: Vec<_> = prefix.split_terminator('/').map(Part::Exact).collect();
    for part in pattern.split('/') {
        parts.push(Part::parse(part, syntax)?);
    }
    if parts.len() > MAX_DEPTH {
        return Err(Error::Pattern);
    }
    Ok(parts)
}

enum Part<'a> {
    Exact(&'a str),
    Wildcard(Wildcard),
    Bracket {
        name: &'a str,
        wildcard: Result<Wildcard, Error>,
    },
}

struct Wildcard {
    tokens: Vec<Token>,
    hidden: bool,
    cost: usize,
}

enum Token {
    Star,
    Any,
    Literal(char),
    Class {
        ranges: Vec<(char, char)>,
        negated: bool,
    },
}

impl<'a> Part<'a> {
    fn parse(part: &'a str, syntax: SelectionSyntax) -> Result<Self, Error> {
        if !part.contains(['*', '?', '[']) {
            return Ok(Self::Exact(part));
        }
        let wildcard = Wildcard::parse(part);
        if syntax.prefers_name(part) {
            Ok(Self::Bracket {
                name: part,
                wildcard,
            })
        } else {
            wildcard.map(Self::Wildcard)
        }
    }
}

impl Wildcard {
    fn parse(part: &str) -> Result<Self, Error> {
        let mut chars = part.chars().peekable();
        let mut tokens = Vec::new();
        while let Some(ch) = chars.next() {
            tokens.push(match ch {
                '*' => Token::Star,
                '?' => Token::Any,
                '[' => {
                    let negated = chars.next_if_eq(&'!').is_some();
                    let mut first = chars.next().ok_or(Error::Pattern)?;
                    let mut ranges = Vec::new();
                    loop {
                        if chars.next_if_eq(&']').is_some() {
                            ranges.push((first, first));
                            break;
                        }
                        if chars.next_if_eq(&'-').is_some() {
                            let last = chars.next().ok_or(Error::Pattern)?;
                            if last == ']' {
                                ranges.extend([(first, first), ('-', '-')]);
                                break;
                            }
                            if last < first {
                                return Err(Error::Pattern);
                            }
                            ranges.push((first, last));
                            if chars.next_if_eq(&']').is_some() {
                                break;
                            }
                        } else {
                            ranges.push((first, first));
                        }
                        first = chars.next().ok_or(Error::Pattern)?;
                    }
                    Token::Class { ranges, negated }
                }
                _ => Token::Literal(ch),
            });
        }
        Ok(Self {
            tokens,
            hidden: part.starts_with('.'),
            cost: part.len(),
        })
    }
}

impl Token {
    fn matches(&self, ch: char) -> bool {
        match self {
            Self::Star => false,
            Self::Any => true,
            Self::Literal(expected) => ch == *expected,
            Self::Class { ranges, negated } => {
                ranges
                    .iter()
                    .any(|(first, last)| (*first..=*last).contains(&ch))
                    != *negated
            }
        }
    }
}

fn matches_name(tokens: &[Token], name: &str) -> bool {
    let mut remaining = name;
    let mut tokens = tokens;
    let mut star = None;
    while let Some(ch) = remaining.chars().next() {
        match tokens.split_first() {
            Some((Token::Star, next)) => {
                star = Some((remaining, next));
                tokens = next;
            }
            Some((token, next)) if token.matches(ch) => {
                remaining = &remaining[ch.len_utf8()..];
                tokens = next;
            }
            _ => {
                let Some((tail, next)) = star else {
                    return false;
                };
                let Some(ch) = tail.chars().next() else {
                    return false;
                };
                remaining = &tail[ch.len_utf8()..];
                tokens = next;
                star = Some((remaining, next));
            }
        }
    }
    tokens.iter().all(|token| matches!(token, Token::Star))
}

#[cfg(test)]
mod tests {
    use super::{Part, pattern_parts};
    use kade_protocol::filesystem::{CopyPath, SelectionSyntax};

    #[test]
    fn only_the_requested_suffix_can_match_wildcards() -> anyhow::Result<()> {
        let request = CopyPath::parse("~/reports/*.txt")?;
        let parts = pattern_parts(
            request,
            "home/a[1]/reports/*.txt",
            SelectionSyntax::Wildcard,
        )?;
        assert!(matches!(
            parts.as_slice(),
            [
                Part::Exact("home"),
                Part::Exact("a[1]"),
                Part::Exact("reports"),
                Part::Wildcard(_)
            ]
        ));
        Ok(())
    }
}
