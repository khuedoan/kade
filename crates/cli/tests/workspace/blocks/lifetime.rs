//! Replay acquisition, membership and Undo on the real host socket.

use crate::fixture::{self, Host};
use kade_client::Error;
use kade_client::api::{self, Response, close_id, request_id};
use kade_protocol::BlockId;
use kade_protocol::api::block::{BlockDescriptor, ServiceSpec};
use kade_protocol::api::request::{ApiRequest, BlockRequest, ServerRequest, SessionRequest};
use kade_protocol::api::server::ServerStatus;
use kade_protocol::api::session::{SessionClose, SessionCreateReceipt, UndoSelector};
use std::fs;
use std::num::NonZeroU128;

fn call(host: &Host, request: &ApiRequest) -> Option<Response> {
    let stream = fixture::connect(&host.socket);
    match api::request(&mut &stream, &mut &stream, request) {
        Ok(reply) => Some(reply),
        Err(Error::Rejected(_)) => None,
        Err(error) => panic!("The provider failed to reply. {error}"),
    }
}

fn status(host: &Host) -> ServerStatus {
    call(host, &ApiRequest::Server(ServerRequest::Status))
        .unwrap()
        .one()
        .unwrap()
}

#[test]
fn lean_service_lifetime() {
    let host = Host::new();
    let session = host
        .json::<SessionCreateReceipt>(&["session", "new", "Work"])
        .id;
    let undo = || fixture::resolve_undo(&host, None, UndoSelector::Latest);
    let root = host.path("source");
    for line in include_str!("../../fixtures/service.tsv").lines() {
        let [path, accepted, changed, visible]: [&str; 4] =
            line.split('\t').collect::<Vec<_>>().try_into().unwrap();
        let key = request_id();
        let mut selection = None;
        let mut block = BlockId(NonZeroU128::MIN);
        let mut steps = path.split(',').peekable();
        while let Some(event) = steps.next() {
            let command = match event {
                "open" | "fail" => {
                    if event == "open" && !root.exists() {
                        fs::create_dir(&root).unwrap();
                    }
                    if event == "fail" && root.exists() {
                        fs::remove_dir(&root).unwrap();
                    }
                    Ok(ApiRequest::Block(BlockRequest::Create {
                        request_id: key,
                        session: None,
                        provider: ServiceSpec::Filesystem {
                            root: root.to_str().unwrap().into(),
                        },
                    }))
                }
                "assign" | "detach" => Ok(ApiRequest::Block(BlockRequest::Assign {
                    block,
                    session: (event == "assign").then_some(session),
                })),
                "close" => Ok(ApiRequest::Block(BlockRequest::Close { block })),
                "hide" => Ok(ApiRequest::Session(SessionRequest::close(
                    *selection.get_or_insert_with(|| SessionClose {
                        id: session,
                        close: close_id(),
                        at: host.version(),
                    }),
                    None,
                ))),
                "undo" => undo(),
                "inspect" => Ok(ApiRequest::Block(BlockRequest::Inspect { block })),
                _ => panic!("{event}"),
            };
            let before = status(&host);
            let reply = command.ok().and_then(|command| call(&host, &command));
            if event == "undo" && reply.is_some() {
                selection = None;
            }
            if steps.peek().is_none() {
                assert_eq!(reply.is_some(), accepted == "true", "{line}");
                assert_eq!(
                    status(&host).version.revision,
                    before.version.revision + u64::from(changed == "true"),
                    "{line}"
                );
            }
            if matches!(event, "open" | "fail")
                && let Some(reply) = reply
            {
                let id = reply.one::<BlockDescriptor>().unwrap().block;
                if block != BlockId(NonZeroU128::MIN) {
                    assert_eq!(id, block, "{line}");
                }
                block = id;
            }
        }
        let reply = call(&host, &ApiRequest::Block(BlockRequest::Inspect { block }));
        let actual = reply.map_or("absent", |reply| {
            let resource = reply.one::<BlockDescriptor>().unwrap();
            assert_eq!(resource.block, block);
            if resource.session == Some(session) {
                "member"
            } else {
                assert_eq!(resource.session, None);
                "detached"
            }
        });
        assert_eq!(actual, visible, "{line}");
        if status(&host).sessions == 0 {
            call(&host, &undo().unwrap()).unwrap();
        }
        if status(&host).services != 0 {
            call(&host, &ApiRequest::Block(BlockRequest::Close { block })).unwrap();
        }
    }
}
