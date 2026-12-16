//! A shell's working directory is display metadata. Never use this value to
//! open a path or choose the start directory for another process.

use crate::{Emulator, terminal_link};
use kade_protocol::api::activity::valid_directory;

/// A decoded OSC 7 path, possibly qualified by a host name.
#[derive(PartialEq, Eq)]
pub struct Directory {
    host: Option<Box<str>>,
    path: Box<str>,
}

impl Directory {
    /// Decode an absolute path or file URI for display only.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        if value.len() > terminal_link::FILE_URI_BUFFER + 255 {
            return None;
        }

        let (host, path) = if let Some(uri) = value.strip_prefix("file://") {
            let (host, path) = uri.split_at(uri.find('/')?);
            let host = match host {
                "" => None,
                name if name.eq_ignore_ascii_case("localhost") => None,
                name if valid_authority(name) => Some(name.into()),
                _ => return None,
            };

            (host, terminal_link::decode_file_path(path)?)
        } else {
            (None, value.to_owned())
        };

        valid_directory(&path).then(|| Self {
            host,
            path: path.into(),
        })
    }

    /// Return the path only when the reported host matches the terminal host.
    #[must_use]
    pub fn for_host(&self, source: Option<&str>) -> Option<&str> {
        if let Some(host) = &self.host
            && !host.eq_ignore_ascii_case(source?)
        {
            return None;
        }

        Some(&self.path)
    }
}

fn valid_authority(name: &str) -> bool {
    name.len() <= 255
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
        && name.bytes().any(|b| b.is_ascii_alphanumeric())
}

impl Emulator {
    /// Return the working directory for display on the reporting host. A named
    /// file URI requires a matching host. A hostless URI uses the shell's host.
    #[must_use]
    pub fn display_directory(&self, host: Option<&str>) -> Option<&str> {
        self.directory.as_ref()?.for_host(host)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GridSize, tests};
    use anyhow::Result;
    use kade_protocol::terminal::Event;

    #[test]
    fn only_the_reporting_host_displays_a_named_directory() -> Result<()> {
        let mut term = Emulator::try_new()?;
        assert_eq!(term.feed(b"\x1b]7;file://worker/var/lib%20"), [] as [u8; 0]);
        assert_eq!(term.display_directory(Some("worker")), None);

        assert_eq!(term.feed(b"one/%C3%A9\x1b\\"), [] as [u8; 0]);
        assert_eq!(
            term.display_directory(Some("Worker")),
            Some("/var/lib one/é")
        );
        assert_eq!(term.display_directory(Some("worker.example")), None);
        assert_eq!(term.display_directory(None), None);
        assert_eq!(
            term.reported_directory(),
            Some("file://worker/var/lib%20one/%C3%A9")
        );

        for (report, expected) in [
            ("file:///", "/"),
            ("file://localhost/a%23b", "/a#b"),
            ("/home/me/notes%20", "/home/me/notes%20"),
            ("/home/me/a\\b", "/home/me/a\\b"),
            ("file:///tmp/$(echo%20name)", "/tmp/$(echo name)"),
        ] {
            assert_eq!(
                term.feed(format!("\x1b]7;{report}\x07").as_bytes()),
                [] as [u8; 0]
            );
            assert_eq!(term.display_directory(None), Some(expected));
        }

        Ok(())
    }

    #[test]
    fn invalid_metadata_cannot_leave_a_stale_directory() -> Result<()> {
        let mut term = Emulator::try_new()?;
        for value in [
            "",
            "relative",
            "https://worker/var",
            "file:notes",
            "file://user@worker/path",
            "file://worker:22/path",
            "file://worker/notes#x",
            "file:///tmp?x",
            "file:////server/share",
            "file:///tmp/%",
            "file:///%GG",
            "file:///tmp/%00",
            "file:///tmp/%1b",
            "file:///tmp/%FF",
            "file:///tmp/%E2%80%AEwrong",
            "file:///tmp/%0Dline",
            "file://worker",
        ] {
            term.feed(b"\x1b]7;file:///previous\x07");
            assert_eq!(term.display_directory(None), Some("/previous"));

            term.feed(format!("\x1b]7;{value}\x07").as_bytes());
            assert_eq!(term.display_directory(Some("worker")), None, "{value:?}");
        }

        assert!(Directory::parse(&format!("/{}", "a".repeat(4096))).is_none());
        Ok(())
    }

    #[test]
    fn restore_replay_and_reset_follow_the_terminal_directory() -> Result<()> {
        let mut host = crate::new_terminal(GridSize::INITIAL)?;
        host.vt_write(b"\x1b]7;file://peer/old%20project\x07\x1b]2;nvim\x07");

        let mut term = Emulator::try_new()?;
        term.feed(b"\x1b]7;file:///previous\x07");
        tests::restore(&mut term, &host)?;
        assert_eq!(term.display_directory(Some("peer")), Some("/old project"));
        assert_eq!(term.display_directory(None), None);
        assert_eq!(term.pane_name(), Some("nvim"));

        term.apply(Event::Replay(b"\x1b]7;file:///new\x07".to_vec()))?;
        assert_eq!(term.display_directory(None), Some("/new"));
        term.feed(b"\x1bc");
        assert_eq!(term.display_directory(None), None);

        term.feed(b"\x1b]7;file:///next\x07");
        term.apply(Event::Reset)?;
        assert_eq!(term.display_directory(None), None);

        term.feed(b"\x1b]7;file:///recent\x07");
        tests::restore(&mut term, &crate::new_terminal(GridSize::INITIAL)?)?;
        assert_eq!(term.display_directory(None), None);
        Ok(())
    }
}
