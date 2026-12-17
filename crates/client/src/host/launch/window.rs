//! Launch a terminal window that a viewer can attach to after placement.

use crate::api::session_id;
use crate::host::Host;
use crate::session::structure::LaunchDirectory;
use crate::{Error, Result};
use kade_protocol::api::block::{LaunchOptions, PaneTarget, Program};
use kade_protocol::api::catalog::PlacementReceipt;
use kade_protocol::api::request::{ApiRequest, SessionRequest, WindowRequest};
use kade_protocol::api::session::{InitialWindow, SessionCreateReceipt};
use kade_protocol::{BootId, RequestId, SessionId, WindowId};

/// Open one terminal window without a viewer.
pub struct WindowLaunch {
    /// The identity of this launch attempt.
    pub request_id: RequestId,
    /// The identity of the new window.
    pub id: WindowId,
    /// The session that owns the window.
    pub session: Option<SessionId>,
    /// How to choose the starting directory.
    pub directory: LaunchDirectory,
    /// Program to start in place of the default shell.
    pub program: Option<Program>,
    /// Environment and presentation overrides.
    pub options: LaunchOptions,
}

impl Host {
    /// Create a session and its first window in one operation.
    ///
    /// # Errors
    /// Reject a changed workspace, a refused launch, or an invalid receipt.
    pub fn create_session_with_window(
        &self,
        epoch: BootId,
        name: Option<String>,
        window: InitialWindow,
    ) -> Result<SessionCreateReceipt> {
        let command = ApiRequest::Session(SessionRequest::Create {
            id: session_id(),
            name,
            initial_windows: vec![window],
        });
        self.workspace_request_in_epoch(&command, Some(epoch))?
            .created_session()
    }

    /// Launch a terminal and confirm its exact placement on the selected host run.
    ///
    /// # Errors
    /// Reject a changed workspace, a refused launch, or an invalid receipt.
    pub fn launch_window(&self, epoch: BootId, launch: WindowLaunch) -> Result<PlacementReceipt> {
        let WindowLaunch {
            request_id,
            id,
            session,
            directory,
            program,
            options,
        } = launch;
        let (cwd, inherit_from) = match directory {
            LaunchDirectory::Default => (None, None),
            LaunchDirectory::Path(path) => (Some(path), None),
            LaunchDirectory::Inherit(process) => (None, Some(process)),
        };
        let command = ApiRequest::Window(WindowRequest::Launch {
            request_id,
            target: PaneTarget::NewWindow {
                id,
                session,
                inherit_from,
            },
            cwd,
            argv: program,
            options,
        });
        let receipt: PlacementReceipt = self
            .workspace_request_in_epoch(&command, Some(epoch))?
            .one(b't')?;
        receipt.validate()?;
        if receipt.version.epoch != epoch
            || receipt.destination.id != id
            || receipt.destination.session != session
        {
            return Err(Error::ReceiptTarget("terminal placement"));
        }
        Ok(receipt)
    }
}
