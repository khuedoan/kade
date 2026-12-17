use super::{Result, Services, WORKSPACE_SOCKET, local};
use crate::admission::PublishedPeer;
use kade_protocol::api::framing::PUBLISHED_PEER;
use kade_protocol::frame;
use kade_transport::iroh::{EndpointId, RecvStream, SendStream};
use std::io;
use tokio::io::AsyncWriteExt as _;

pub(super) async fn relay(
    services: &Services,
    device: EndpointId,
    mut send: SendStream,
    recv: RecvStream,
) -> Result<()> {
    let path = services.workspace.join(WORKSPACE_SOCKET);
    let Ok(mut backend) = local::connect(&path).await else {
        return super::reject(&mut send).await;
    };

    let peer = PublishedPeer {
        id: *device.as_bytes(),
        forward: services.forward.clone(),
        reverse: services.reverse.clone(),
    };
    let body = serde_json::to_vec(&peer).map_err(io::Error::other)?;
    let mut header = Vec::new();
    frame::write_frame(&mut header, PUBLISHED_PEER, &body)?;
    backend.write_all(&header).await?;
    super::relay(send, recv, Some(backend)).await
}
