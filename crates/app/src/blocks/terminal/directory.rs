//! One directory label for pane headers, tab rows, tooltips and pane search.

use crate::blocks::terminal::pane::Pane;
use crate::workspace::WorkspaceView;
use kade_terminal::Emulator;

impl WorkspaceView {
    pub(crate) fn pane_directory<'a>(&'a self, pane: &'a Pane) -> Option<&'a str> {
        pane.terminal
            .as_ref()
            .and_then(|terminal| display(terminal, self.catalog().reported_host()))
            .or_else(|| {
                self.host_activity()
                    .metadata(pane.process?)?
                    .directory
                    .as_deref()
            })
    }
}

fn display<'a>(terminal: &'a Emulator, host: Option<&str>) -> Option<&'a str> {
    terminal.display_directory(host).or_else(|| {
        let title = terminal.terminal_title()?;
        let path = title.rsplit_once(": ").map_or(title, |(_, path)| path);
        (path.starts_with('/') || path.starts_with("~/") || path == "~").then_some(path)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;

    #[test]
    fn matching_directory_metadata_takes_priority_over_the_title() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.feed(b"\x1b]2;zsh: ~/old\x07\x1b]7;file://mac/Users/me/saved\x07");
        assert_eq!(display(&terminal, Some("mac")), Some("/Users/me/saved"));
        assert_eq!(display(&terminal, None), Some("~/old"));
        Ok(())
    }

    #[test]
    fn a_matching_remote_catalog_name_can_arrive_after_the_output() -> Result<()> {
        let mut terminal = Emulator::try_new()?;
        terminal.feed(b"\x1b]2;vim\x07\x1b]7;file://worker/srv/project%20a\x07");

        assert_eq!(display(&terminal, None), None);
        assert_eq!(display(&terminal, Some("lab")), None);
        assert_eq!(display(&terminal, Some("WORKER")), Some("/srv/project a"));
        assert_eq!(terminal.pane_name(), Some("vim"));

        terminal.feed(b"\x1b]7;file://other/not-ours\x07");
        assert_eq!(display(&terminal, Some("worker")), None);
        terminal.feed(b"\x1b]7;file:///srv/neutral\x07");
        assert_eq!(display(&terminal, None), Some("/srv/neutral"));
        Ok(())
    }
}
