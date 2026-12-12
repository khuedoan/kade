use super::{LAUNCH_ATTACH, Request, WorkspaceError, acknowledge, decode, reject};
use crate::api::block::{PaneTarget, TerminalBinding};
use crate::api::catalog::{CatalogVersion, PlacementReceipt};
use crate::api::discovery::WORKSPACE_PROTOCOL;
use crate::api::framing::tests::{EPOCH, OTHER, process};
use crate::api::window::{TiledLayout, WindowFocus, WindowLayout, WindowView};
use crate::terminal::{Address, CURSOR, Geometry, GridSize, Position};
use crate::{ErrorCode, frame};
use anyhow::Result;
use kade_session::BootId;
use serde_json::json;

const TAB: &str = "0123456789abcdef0123456789abcdef";
const REQUEST_ID: super::RequestId = super::RequestId::new([17; 16]).unwrap();
const SIZE: GridSize = GridSize {
    columns: 173,
    rows: 57,
};

fn tab() -> WindowView {
    WindowView {
        focus: WindowFocus::new(process().block),
        id: TAB.parse().unwrap(),
        session: None,
        layout: WindowLayout {
            name: "Build".into(),
            automatic_name: false,
            blocks: vec![process().block],
            tree: TiledLayout::Pane { pane: 0 },
            floating: vec![],
        },
    }
}

fn create() -> Request {
    Request::new(
        EPOCH,
        REQUEST_ID,
        PaneTarget::NewWindow {
            id: TAB.parse().unwrap(),
            session: None,
            inherit_from: None,
        },
        None,
        SIZE.try_into().unwrap(),
    )
}

fn payload(request: &Request) -> Result<Vec<u8>> {
    let bytes = request.encode()?;
    let mut input = bytes.as_slice();
    let (op, body) = frame::read_frame(&mut input)?;
    assert_eq!(op, LAUNCH_ATTACH);
    assert!(input.is_empty(), "launch must occupy one frame");
    Ok(body)
}

#[test]
fn an_uncertain_launch_has_no_create_fallback() -> Result<()> {
    let request = create();
    let checked = decode(&payload(&request)?, EPOCH)?;
    assert_eq!(GridSize::from(checked.create.unwrap().grid), SIZE);
    let lookup = request.resolve();
    assert!(
        lookup.is_resolution(),
        "the recovery path must be read-only"
    );
    let resolved = decode(&payload(&lookup)?, EPOCH)?;
    assert_eq!(resolved.request_id, checked.request_id);
    assert_eq!(resolved.tab, TAB.parse().unwrap());
    assert_eq!(resolved.pane, format!("shell-{TAB}"));
    assert!(
        resolved.create.is_none(),
        "lookup must not dispatch creation"
    );
    Ok(())
}

#[test]
fn identity_and_dimensions_are_checked_before_launch() -> Result<()> {
    let body = payload(&create())?;
    let invalid = |bytes: &[u8], epoch: BootId| {
        decode(bytes, epoch)
            .map(drop)
            .expect_err("accepted an invalid managed launch");
    };

    invalid(&body, OTHER);
    invalid(&payload(&create().resolve())?, OTHER);

    let mut message: serde_json::Value = serde_json::from_slice(&body)?;
    message["protocol"] = json!(WORKSPACE_PROTOCOL + 1);
    invalid(&serde_json::to_vec(&message)?, EPOCH);
    message["protocol"] = json!(WORKSPACE_PROTOCOL);
    for grid in [
        [0, 0, 0, 80, 0, 9, 0, 19],
        [0, 24, 0, 0, 0, 9, 0, 19],
        [1, 45, 0, 80, 0, 9, 0, 19],
        [0, 24, 2, 89, 0, 9, 0, 19],
        [0, 24, 0, 80, 0, 0, 0, 18],
        [0, 24, 0, 80, 255, 255, 0, 18],
    ] {
        message["action"]["grid"] = json!(grid);
        invalid(&serde_json::to_vec(&message)?, EPOCH);
    }

    let mut lookup: serde_json::Value = serde_json::from_slice(&payload(&create().resolve())?)?;
    lookup["action"]["target"] = message["action"]["target"].clone();
    invalid(&serde_json::to_vec(&lookup)?, EPOCH);
    Ok(())
}

fn confirmation(request_id: super::RequestId, epoch: BootId, tab: &WindowView) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let version = CatalogVersion {
        epoch,
        revision: 12,
    };
    acknowledge(
        &mut bytes,
        request_id,
        PlacementReceipt {
            version,
            terminal: TerminalBinding {
                name: format!("shell-{TAB}"),
                process: process(),
            },
            destination: tab.clone(),
        },
    )?;
    let position = Position::new([3; 16], 9);
    frame::write_frame(&mut bytes, CURSOR, &position.encode())?;
    Ok(bytes)
}

#[test]
fn only_an_explicit_refusal_proves_that_launch_did_not_commit() -> Result<()> {
    let request = create();
    let failed = |mut bytes: &[u8]| request.receive(&mut bytes).map(drop).unwrap_err();
    let mut refused = Vec::new();
    reject(&mut refused, ErrorCode::Restarted, "stale epoch")?;
    assert!(
        matches!(failed(&refused), WorkspaceError::LaunchRejected(_)),
        "expected a typed refusal"
    );

    let mut invalid = Vec::new();
    frame::write_frame(&mut invalid, super::REJECTED, b"unknown")?;
    assert!(matches!(
        failed(&invalid),
        WorkspaceError::InvalidRejection(_)
    ));
    let mut reply = confirmation(REQUEST_ID, EPOCH, &tab())?;
    for prefix in 0..reply.len() {
        assert!(
            !matches!(failed(&reply[..prefix]), WorkspaceError::LaunchRejected(_)),
            "truncated receipt at {prefix}"
        );
    }
    frame::write_frame(&mut reply, b'o', b"first output")?;
    let mut input = reply.as_slice();
    let receipt = request.receive(&mut input)?;
    assert_eq!(receipt.position.0.revision(), 9);
    assert_eq!(receipt.placement.version.revision, 12);
    assert_eq!(
        frame::read_frame(&mut input)?,
        (b'o', b"first output".to_vec())
    );
    Ok(())
}

#[test]
fn a_mismatched_receipt_cannot_release_pending_input() -> Result<()> {
    let wrong = |request_id, epoch: BootId, tab: &WindowView| -> Result<()> {
        let bytes = confirmation(request_id, epoch, tab)?;
        create()
            .receive(&mut bytes.as_slice())
            .map(drop)
            .expect_err("accepted another request's terminal");
        Ok(())
    };
    wrong(super::RequestId::new([18; 16]).unwrap(), EPOCH, &tab())?;
    wrong(REQUEST_ID, OTHER, &tab())?;
    let mut other = tab();
    other.layout.blocks[0] = Address::decode(&[2; 48])?.block;
    other.focus = WindowFocus::new(other.layout.blocks[0]);
    wrong(REQUEST_ID, EPOCH, &other)?;
    other = tab();
    other.layout.tree = TiledLayout::Pane { pane: 1 };
    wrong(REQUEST_ID, EPOCH, &other)
}

#[test]
fn checked_launch_requires_the_confirmed_runtime() -> Result<()> {
    let replacement = Address::decode(&[2; 48])?;
    for address in [process(), replacement] {
        let mut reply = Vec::new();
        let version = CatalogVersion {
            epoch: EPOCH,
            revision: 12,
        };
        acknowledge(
            &mut reply,
            REQUEST_ID,
            PlacementReceipt {
                version,
                terminal: TerminalBinding {
                    name: format!("shell-{TAB}"),
                    process: address,
                },
                destination: tab(),
            },
        )?;
        frame::write_frame(&mut reply, CURSOR, &Position::new([3; 16], 9).encode())?;
        let result = create().receive(&mut reply.as_slice());
        if address == process() {
            assert_eq!(result?.placement.terminal.process, address);
        } else {
            result
                .map(drop)
                .expect_err("accepted a process in another runtime");
        }
    }
    Ok(())
}

#[test]
fn a_launch_carries_the_measured_cells() -> Result<()> {
    let grid = Geometry::try_from(SIZE)
        .unwrap()
        .with_cells(11, 23)
        .unwrap();
    let target = PaneTarget::NewWindow {
        id: TAB.parse().unwrap(),
        session: None,
        inherit_from: None,
    };
    let request = Request::new(EPOCH, REQUEST_ID, target, None, grid);
    let checked = decode(&payload(&request)?, EPOCH)?;
    assert_eq!(checked.create.unwrap().grid, grid);
    Ok(())
}
