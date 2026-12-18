//! A publisher can stay online while the workspace behind it is replaced.

use super::{HOST, api, serve, support};
use anyhow::Result;
use kade_client::api::{CommandSession, Reply, read_reply};
use kade_protocol::api::catalog::WorkspaceSnapshot;
use kade_protocol::api::discovery::ProtocolPolicy;
use kade_protocol::api::framing::{CHECKED_COMMAND, PROBE};
use kade_protocol::api::request::{ApiRequest, BlockRequest};
use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

fn rename(
    session: &CommandSession,
    socket: &Path,
    label: &str,
    expected_streams: &[Option<u8>],
) -> Result<()> {
    let catalog: WorkspaceSnapshot = serde_json::from_value(api(socket, &["api", "catalog"]))?;
    let command = ApiRequest::Block(BlockRequest::Rename {
        terminal: catalog.catalog.process("main").unwrap(),
        label: Some(label.into()),
    });
    let mut streams = Vec::new();
    let result = session.request(
        |first| {
            streams.push(first.first().copied());
            let mut stream = UnixStream::connect(socket)?;
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            stream.write_all(first)?;
            Ok((stream.try_clone()?, stream))
        },
        &command,
        None,
        ProtocolPolicy::Exact,
    );

    assert_eq!(streams, expected_streams);
    let (mut reader, _writer, _) = result?;
    assert!(matches!(
        read_reply(&mut reader, &command)?,
        Reply::Record(b't', _)
    ));
    assert_eq!(read_reply(&mut reader, &command)?, Reply::Finished(None));
    Ok(())
}

#[test]
fn a_new_workspace_epoch_rejects_a_warm_edit_without_replay() -> Result<()> {
    let session = CommandSession::default();
    let checked = [Some(CHECKED_COMMAND)];
    let previous = support::private_runtime();
    let original = previous.path().join("workspace.sock");
    {
        let _server = serve(Path::new(HOST), &original);
        rename(&session, &original, "First", &[Some(PROBE)])?;
        rename(&session, &original, "Second", &checked)?;
        let catalog = api(&original, &["api", "catalog"]);
        assert_eq!(catalog["terminals"][0]["label"], "Second");
    }

    let next = support::private_runtime();
    let socket = next.path().join("workspace.sock");
    let _server = serve(Path::new(HOST), &socket);
    let before = api(&socket, &["api", "catalog"]);

    rename(&session, &socket, "Stale", &checked)
        .expect_err("a replacement host cannot accept the previous command session");
    assert_eq!(api(&socket, &["api", "catalog"]), before);

    rename(&session, &socket, "Explicit", &[Some(PROBE)])?;
    let after = api(&socket, &["api", "catalog"]);
    assert_eq!(after["terminals"][0]["label"], "Explicit");
    assert_eq!(after["revision"], before["revision"].as_u64().unwrap() + 1);
    Ok(())
}
