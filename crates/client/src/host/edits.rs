//! Confirm the host response before a workspace edit reaches any view.

use super::Host;
use crate::Result;
use crate::block::label::Rename;
use crate::session::structure::{Focus, StructureRequest};
use kade_protocol::WindowId;
use kade_protocol::api::window::FileWindow;

use kade_protocol::api::catalog::CatalogVersion;
use kade_protocol::api::request::{ApiRequest, BlockRequest, WindowRequest};
use kade_protocol::api::window::LayoutEdit;

impl Host {
    /// Select a window or block after earlier input and edits.
    ///
    /// # Errors
    /// Reject a canceled request, a different host generation or an invalid placement.
    pub(crate) fn focus(&self, request: &StructureRequest, focus: Focus) -> Result<CatalogVersion> {
        request.wait()?;
        let window = request.tab();
        let command = match focus {
            Focus::Window => ApiRequest::Window(WindowRequest::Focus { window }),
            Focus::Block(process) => ApiRequest::Block(BlockRequest::Focus {
                window,
                block: process.block,
            }),
            Focus::Zoom(process) => ApiRequest::Block(BlockRequest::Zoom {
                window,
                block: process.block,
            }),
        };
        self.workspace_request_in_epoch(&command, Some(request.epoch()))?
            .version()
    }

    /// Send an admitted layout edit after earlier edits of this tab finish.
    ///
    /// # Errors
    /// Fail on cancellation, rejection or a receipt from a different server run.
    pub(crate) fn edit_layout(
        &self,
        request: &StructureRequest,
        edit: LayoutEdit,
    ) -> Result<CatalogVersion> {
        request.wait()?;
        let id = request.tab();
        let command = match edit {
            LayoutEdit::Split(resize) => WindowRequest::Resize { id, resize },
            LayoutEdit::Float(edit) => WindowRequest::Layer { id, edit },
            LayoutEdit::Place {
                pane,
                target,
                placement,
            } => WindowRequest::Arrange {
                id,
                pane,
                target,
                placement,
            },
        };
        self.workspace_request_in_epoch(&ApiRequest::Window(command), Some(request.epoch()))?
            .version()
    }

    /// Change the label only on the selected process.
    ///
    /// # Errors
    /// Reject a different run, a replaced process or a missing receipt.
    pub fn rename_pane(&self, request: &Rename) -> Result<CatalogVersion> {
        let command = ApiRequest::Block(BlockRequest::Rename {
            terminal: request.process(),
            label: request.label().map(str::to_owned),
        });
        self.workspace_request_in_epoch(&command, Some(request.epoch()))?
            .version()
    }
}

impl Host {
    /// Publish a mixed layout using the last observed file revision.
    ///
    /// # Errors
    /// Reject a stale edit, invalid layout or host change.
    pub fn edit_files(
        &self,
        id: WindowId,
        at: CatalogVersion,
        content: Option<FileWindow>,
    ) -> Result<CatalogVersion> {
        let command = ApiRequest::Window(WindowRequest::Files {
            id,
            at,
            content: content.map(Box::new),
        });
        self.workspace_request_in_epoch(&command, Some(at.epoch))?
            .version()
    }
}
