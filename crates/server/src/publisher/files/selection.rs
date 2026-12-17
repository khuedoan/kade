//! Select paths on the publisher without invoking a shell or following wildcard matches.

use super::{Error, resolve, send_error};
use kade_paths::transfer::MAX_DEPTH;
use kade_protocol::filesystem::{
    CopyPath, DownloadHeader, DownloadMode, EXACT_SELECTION_REPLY, MAX_HOST_PATH, SelectedPaths,
    SelectionMode, SelectionSyntax, copy_path,
};
use kade_transport::iroh::transfer::{CopyTask, IDLE_TIMEOUT};
use kade_transport::iroh::{Error as StreamError, RecvStream, SendStream};
use std::io::{self, ErrorKind};
use std::slice;
use tokio::time;

const MAX_VISITS: usize = 16_384;
const MAX_MATCH_WORK: usize = 8 * 1024 * 1024;
mod unix;
use unix::Directory;

#[derive(Clone, Copy)]
enum Entry {
    File,
    Directory,
    Link,
    Other,
}

struct SearchRoot<'a> {
    directory: Directory,
    path: String,
    parts: Vec<Part<'a>>,
}

pub(in crate::publisher) async fn receive(
    mut send: SendStream,
    mut recv: RecvStream,
    syntax: SelectionSyntax,
) -> Result<(), StreamError> {
    send.write_all(&[0]).await?;
    let reply = tokio::select! {
        biased;
        _ = send.acknowledged() => return Ok(()),
        result = selection(&mut recv, syntax) => result,
    };
    match reply {
        Ok(bytes) => {
            time::timeout(IDLE_TIMEOUT, send.write_all(&bytes)).await??;
            send.finish()
        }
        Err(Error::Stream(error)) if error.canceled() => Ok(()),
        Err(error) => send_error(&mut send, error).await,
    }
}

async fn selection(recv: &mut RecvStream, syntax: SelectionSyntax) -> Result<Vec<u8>, Error> {
    let mut header = [0; 4];
    time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut header)).await??;
    let [hi, lo, count_hi, count_lo] = header;
    let request = DownloadHeader::decode([hi, lo])?;
    let (mode, limit) = SelectionMode::decode([count_hi, count_lo]).map_err(|_| Error::Pattern)?;
    if request.mode != DownloadMode::Read {
        return Err(Error::Pattern);
    }
    let mut path = vec![0; request.path_len];
    time::timeout(IDLE_TIMEOUT, recv.read_exact(&mut path)).await??;
    time::timeout(IDLE_TIMEOUT, recv.expect_end()).await??;
    let paths = CopyTask::spawn(move |canceled| {
        let source = CopyPath::parse(str::from_utf8(&path)?)?;
        let pattern = resolve(source)?;
        if mode == SelectionMode::ResolveParent {
            return unix::resolve_literal(&pattern).map(SelectedPaths::Exact);
        }
        let root = unix::scan_root(source, &pattern, syntax, mode)?;
        let mut scan = Selection {
            paths: Vec::new(),
            remaining_visits: MAX_VISITS,
            remaining_match_work: MAX_MATCH_WORK,
            limit,
            recursive: request.recursive,
            expanded: syntax == SelectionSyntax::Wildcard,
            follow_parents: mode == SelectionMode::ResolvePrefix,
            canceled,
        };
        scan.visit(&root.directory, &root.path, &root.parts)?;
        scan.finish()
    })
    .await??;

    let (status, paths) = match &paths {
        SelectedPaths::Exact(path) => {
            let status = if syntax == SelectionSyntax::PreferBracketNames {
                EXACT_SELECTION_REPLY
            } else {
                0
            };
            (status, slice::from_ref(path))
        }
        SelectedPaths::Pattern(paths) => (0, paths.as_slice()),
    };
    let mut reply = vec![status];
    let count = u16::try_from(paths.len()).map_err(|_| Error::SelectionLimit)?;
    reply.extend(count.to_be_bytes());
    for path in paths {
        let length = u16::try_from(path.len()).map_err(|_| Error::SelectionLimit)?;
        reply.extend(length.to_be_bytes());
        reply.extend(path.as_bytes());
    }
    Ok(reply)
}

struct Selection<F> {
    paths: Vec<String>,
    remaining_visits: usize,
    remaining_match_work: usize,
    limit: usize,
    recursive: bool,
    expanded: bool,
    follow_parents: bool,
    canceled: F,
}

impl<F: Fn() -> bool> Selection<F> {
    fn finish(mut self) -> Result<SelectedPaths, Error> {
        if self.paths.is_empty() {
            return Err(Error::NoMatches);
        }
        if !self.expanded {
            let [path] = self.paths.try_into().map_err(|_| Error::SelectionLimit)?;
            return Ok(SelectedPaths::Exact(path));
        }
        self.paths.sort_unstable();
        Ok(SelectedPaths::Pattern(self.paths))
    }

    fn count_visit(&mut self) -> Result<(), Error> {
        self.remaining_visits = self
            .remaining_visits
            .checked_sub(1)
            .ok_or(Error::SelectionLimit)?;
        if (self.canceled)() {
            return Err(io::Error::from(ErrorKind::Interrupted).into());
        }
        Ok(())
    }

    fn visit(
        &mut self,
        directory: &Directory,
        parent: &str,
        parts: &[Part<'_>],
    ) -> Result<(), Error> {
        let Some((part, rest)) = parts.split_first() else {
            return Ok(());
        };
        match part {
            Part::Exact(name) => {
                self.count_visit()?;
                if !self.expanded && rest.is_empty() {
                    return self.push(format!("{parent}/{name}"));
                }
                self.entry(directory, parent, name, rest)
            }
            Part::Wildcard(wildcard) => self.expand(directory, parent, wildcard, rest),
            Part::Bracket { name, wildcard } => {
                self.count_visit()?;
                if let Some(kind) = unix::entry(directory, name)? {
                    return self.selected_entry(directory, parent, name, kind, rest);
                }
                let wildcard = wildcard.as_ref().map_err(|_| Error::Pattern)?;
                self.expand(directory, parent, wildcard, rest)
            }
        }
    }

    fn expand(
        &mut self,
        directory: &Directory,
        parent: &str,
        wildcard: &Wildcard,
        rest: &[Part<'_>],
    ) -> Result<(), Error> {
        self.expanded = true;
        for entry in unix::names(directory)? {
            self.count_visit()?;
            let entry = entry?;
            let Some(name) = entry.to_str() else {
                continue;
            };
            if matches!(name, "." | "..") || (name.starts_with('.') && !wildcard.hidden) {
                continue;
            }
            self.remaining_match_work = self
                .remaining_match_work
                .checked_sub(name.len() * wildcard.cost)
                .ok_or(Error::SelectionLimit)?;
            if matches_name(&wildcard.tokens, name) {
                self.entry(directory, parent, name, rest)?;
            }
        }
        Ok(())
    }

    fn entry(
        &mut self,
        directory: &Directory,
        parent: &str,
        name: &str,
        rest: &[Part<'_>],
    ) -> Result<(), Error> {
        let Some(kind) = unix::entry(directory, name)? else {
            return Ok(());
        };
        self.selected_entry(directory, parent, name, kind, rest)
    }

    fn selected_entry(
        &mut self,
        directory: &Directory,
        parent: &str,
        name: &str,
        kind: Entry,
        rest: &[Part<'_>],
    ) -> Result<(), Error> {
        let path = format!("{parent}/{name}");
        if path.len() > MAX_HOST_PATH {
            return Err(Error::SelectionLimit);
        }
        if rest.is_empty() {
            if !self.expanded
                || matches!(kind, Entry::File)
                || (matches!(kind, Entry::Directory) && self.recursive)
            {
                self.push(path)?;
            }
        } else if matches!(kind, Entry::Directory) {
            let directory = unix::directory(directory, name)?;
            self.visit(&directory, &path, rest)?;
        } else if !self.expanded {
            if matches!(kind, Entry::Link) {
                if !self.follow_parents {
                    return Err(Error::LinkedSource);
                }
                let (directory, path) = unix::resolve_directory(&path)?;
                return self.visit(&directory, &path, rest);
            }
            return Err(io::Error::from(ErrorKind::NotADirectory).into());
        }
        Ok(())
    }

    fn push(&mut self, path: String) -> Result<(), Error> {
        if path.len() > MAX_HOST_PATH || self.paths.len() == self.limit {
            return Err(Error::SelectionLimit);
        }
        copy_path(&path)?;
        self.paths.push(path);
        Ok(())
    }
}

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
