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
